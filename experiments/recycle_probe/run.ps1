# 일회용 GitHub Actions VM에서만 실행하는 실험. 휴지통 설정을 바꾸고, 이 스크립트가 만든 테스트 파일만 지운다.
$ErrorActionPreference = 'Continue'
$probe = Join-Path $PSScriptRoot 'target\debug\recycle_probe.exe'
# 휴지통 설정을 바꾸는 볼륨과 같은 볼륨(C:)에 테스트 파일을 둔다.
$work = 'C:\bium-probe'
New-Item -ItemType Directory -Force $work | Out-Null
function New-TestFile([string]$name, [int]$mb) { $p = Join-Path $work $name; $f = [IO.File]::Create($p); $f.SetLength([int64]$mb * 1MB); $f.Close(); $p }
function Show-Bin([string]$title) {
  $sid = ([Security.Principal.WindowsIdentity]::GetCurrent()).User.Value
  "--- recycle bin ($title):"
  Get-ChildItem -Force "C:\`$Recycle.Bin\$sid" -ErrorAction SilentlyContinue | ForEach-Object { '    {0} {1}' -f $_.Name, $_.Length }}
"whoami: $(whoami)  session: $([Diagnostics.Process]::GetCurrentProcess().SessionId)  work: $work"
$vol = (mountvol C:\ /L).Trim()
$guid = [regex]::Match($vol, '\{[^}]+\}').Value
$bb = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket\Volume\$guid"
"C: volume $vol -> $bb"
"existing BitBucket keys:"; Get-ChildItem -Recurse 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket' -ErrorAction SilentlyContinue | ForEach-Object { '  ' + $_.Name; $_.GetValueNames() | ForEach-Object { '    ' } }

"`n===== 1. baseline (default settings), 1 MB file"
& $probe recycle abort (New-TestFile 'base.bin' 1)
Show-Bin 'after baseline'

"`n===== 2. subst drive (no recycle bin)"
subst Q: $work
& $probe recycle abort (New-TestFile 'subst-a.bin' 1).Replace($work, 'Q:')
& $probe trash noabort (New-TestFile 'subst-b.bin' 1).Replace($work, 'Q:')
subst Q: /d

"`n===== 3. MaxCapacity = 2 MB, 5 MB file (too big)"
New-Item -Force $bb | Out-Null
Set-ItemProperty $bb -Name MaxCapacity -Type DWord -Value 2
Set-ItemProperty $bb -Name NukeOnDelete -Type DWord -Value 0
Get-ItemProperty $bb | Select-Object MaxCapacity, NukeOnDelete | Out-String
& $probe recycle abort (New-TestFile 'big-a.bin' 5)
"-- same without abort (trash crate flags):"
& $probe trash noabort (New-TestFile 'big-b.bin' 5)
"-- with FOFX_RECYCLEONDELETE|EARLYFAILURE, no abort:"
& $probe recycle noabort (New-TestFile 'big-c.bin' 5)
Show-Bin 'after too big'

"`n===== 4. MaxCapacity = 3 MB, existing items: does a new 2 MB item evict older ones?"
Set-ItemProperty $bb -Name MaxCapacity -Type DWord -Value 3
& $probe recycle abort (New-TestFile 'fill-a.bin' 2)
Show-Bin 'after fill-a'
& $probe recycle abort (New-TestFile 'fill-b.bin' 2)
Show-Bin 'after fill-b'

"`n===== 5. NukeOnDelete = 1 (volume)"
Set-ItemProperty $bb -Name MaxCapacity -Type DWord -Value 100000
Set-ItemProperty $bb -Name NukeOnDelete -Type DWord -Value 1
& $probe recycle abort (New-TestFile 'nuke-a.bin' 1)
& $probe trash noabort (New-TestFile 'nuke-b.bin' 1)
Set-ItemProperty $bb -Name NukeOnDelete -Type DWord -Value 0

"`n===== 6. global NukeOnDelete policy-like value under BitBucket (older layout)"
$g = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket'
Set-ItemProperty $g -Name NukeOnDelete -Type DWord -Value 1
& $probe recycle abort (New-TestFile 'gnuke-a.bin' 1)
Remove-ItemProperty $g -Name NukeOnDelete

"`n===== 7. file opened by another handle without FILE_SHARE_DELETE (in use)"
$p = New-TestFile 'locked.bin' 1
$fs = [IO.File]::Open($p, 'Open', 'Read', 'Read')
& $probe recycle abort $p
$fs.Close()

"`n===== remaining test files"
Get-ChildItem $work | ForEach-Object { '  ' + $_.Name }
