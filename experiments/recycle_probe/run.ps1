# 일회용 GitHub Actions VM에서만 실행하는 실험. 휴지통 설정을 바꾸고, 이 스크립트가 만든 테스트 파일만 지운다.
$ErrorActionPreference = 'Continue'
$probe = Join-Path $PSScriptRoot 'target\debug\recycle_probe.exe'
# 휴지통 설정을 바꾸는 볼륨과 같은 볼륨(C:)에 테스트 파일을 둔다.
$work = 'C:\bium-probe'
New-Item -ItemType Directory -Force $work | Out-Null
$sid = ([Security.Principal.WindowsIdentity]::GetCurrent()).User.Value
function New-TestFile([string]$name, [int]$mb) { $p = Join-Path $work $name; $f = [IO.File]::Create($p); $f.SetLength([int64]$mb * 1MB); $f.Close(); $p }
function Show-Bin([string]$title) {
  "--- recycle bin ($title):"
  Get-ChildItem -Force "C:\`$Recycle.Bin\$sid" -ErrorAction SilentlyContinue | ForEach-Object { '    {0} {1}' -f $_.Name, $_.Length }
}
# 대화 상자가 떠서 멈추면 60초 뒤에 끝낸다(그 자체가 결과다).
function Invoke-Probe([string[]]$probeArgs) {
  $out = Join-Path $env:RUNNER_TEMP ('probe-' + [guid]::NewGuid() + '.txt')
  $p = Start-Process -FilePath $probe -ArgumentList ($probeArgs | ForEach-Object { '"' + $_ + '"' }) -NoNewWindow -PassThru -RedirectStandardOutput $out
  if (-not $p.WaitForExit(60000)) { "  !! TIMEOUT (probably a confirmation dialog) - killed"; $p.Kill() }
  Get-Content $out
}
$vol = (mountvol C:\ /L).Trim()
$guid = [regex]::Match($vol, '\{[^}]+\}').Value
$bb = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket\Volume\$guid"
"C: volume $vol"
New-Item -Force $bb | Out-Null

"`n===== 1. baseline: direct file + direct folder"
Invoke-Probe @('direct', (New-TestFile 'base.bin' 1))
New-Item -ItemType Directory -Force "$work\dir1" | Out-Null; [IO.File]::WriteAllText("$work\dir1\x.txt", 'x')
Invoke-Probe @('direct', "$work\dir1")
Show-Bin 'after baseline'

"`n===== 2. subst drive (no recycle bin): direct"
subst Q: $work
Invoke-Probe @('direct', (New-TestFile 'subst-a.bin' 1).Replace($work, 'Q:'))
subst Q: /d

"`n===== 3. MaxCapacity = 2 MB, 5 MB file (too big)"
Set-ItemProperty $bb -Name MaxCapacity -Type DWord -Value 2
Set-ItemProperty $bb -Name NukeOnDelete -Type DWord -Value 0
"-- direct:"
Invoke-Probe @('direct', (New-TestFile 'big-a.bin' 5))
"-- IFileOperation recycle flags + abort-if-no-0x80:"
Invoke-Probe @('recycle', 'abort', (New-TestFile 'big-b.bin' 5))
"-- IFileOperation trash-crate flags (FOF_WANTNUKEWARNING), no abort:"
Invoke-Probe @('trash', 'noabort', (New-TestFile 'big-c.bin' 5))
"-- direct, folder whose total (5 MB) exceeds the bin:"
New-Item -ItemType Directory -Force "$work\bigdir" | Out-Null; $f = [IO.File]::Create("$work\bigdir\in.bin"); $f.SetLength(5MB); $f.Close()
Invoke-Probe @('direct', "$work\bigdir")
Show-Bin 'after too big'

"`n===== 4. MaxCapacity = 3 MB: a new 2 MB item when 2 MB is already in the bin (eviction?)"
Set-ItemProperty $bb -Name MaxCapacity -Type DWord -Value 3
Invoke-Probe @('direct', (New-TestFile 'fill-a.bin' 2))
Show-Bin 'after fill-a'
Invoke-Probe @('direct', (New-TestFile 'fill-b.bin' 2))
Show-Bin 'after fill-b'

"`n===== 5. NukeOnDelete = 1 (volume)"
Set-ItemProperty $bb -Name MaxCapacity -Type DWord -Value 100000
Set-ItemProperty $bb -Name NukeOnDelete -Type DWord -Value 1
"-- direct:"
Invoke-Probe @('direct', (New-TestFile 'nuke-a.bin' 1))
"-- IFileOperation recycle flags + abort-if-no-0x80:"
Invoke-Probe @('recycle', 'abort', (New-TestFile 'nuke-b.bin' 1))
Set-ItemProperty $bb -Name NukeOnDelete -Type DWord -Value 0

"`n===== 6. in use (opened without FILE_SHARE_DELETE): direct"
$p = New-TestFile 'locked.bin' 1
$fs = [IO.File]::Open($p, 'Open', 'Read', 'Read')
Invoke-Probe @('direct', $p)
$fs.Close()

"`n===== 7. read-only attribute file: direct"
$p = New-TestFile 'readonly.bin' 1
Set-ItemProperty $p -Name IsReadOnly -Value $true
Invoke-Probe @('direct', $p)

"`n===== 8. long path (> 260 chars): direct, plain and \?\ prefixed"
$long = $work + '\' + ('d' * 120) + '\' + ('e' * 120)
New-Item -ItemType Directory -Force ('\\?\' + $long) | Out-Null
foreach ($n in 'long-a.bin', 'long-b.bin') { $f = [IO.File]::Create('\\?\' + $long + '\' + $n); $f.SetLength(1MB); $f.Close() }
"path length: $(($long + '\long-a.bin').Length)  LongPathsEnabled: $((Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\FileSystem').LongPathsEnabled)"
Invoke-Probe @('direct', ($long + '\long-a.bin'))
Invoke-Probe @('direct', ('\\?\' + $long + '\long-b.bin'))

"`n===== 9. hard link (2 names): direct moves one name"
$h1 = New-TestFile 'hl-a.bin' 1
New-Item -ItemType HardLink -Path "$work\hl-b.bin" -Target $h1 | Out-Null
Invoke-Probe @('direct', $h1)
"hl-b exists: $(Test-Path "$work\hl-b.bin")"

"`n===== remaining test files"
Get-ChildItem -Recurse $work | ForEach-Object { '  ' + $_.FullName + ' ' + $_.Length }
Show-Bin 'end'
