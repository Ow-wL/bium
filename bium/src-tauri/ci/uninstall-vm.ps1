# 프로그램 제거 실행(v0.7)의 일회용 VM 통합 테스트(설계 7장 3층)를 부른다. GitHub Actions 일회용 VM에서만 실행한다.
# 합성 MSI·NSIS 패키지를 만들어 실제로 시스템 전체 설치(HKLM 등록)를 한 뒤, 비움의 제거 경로로 실제 제거 프로그램을
# 실행한다. 사용자 PC에서 실행하지 않는다.
#
# 테스트를 하나씩 따로 프로세스로, 아래 순서대로 부른다. 하나라도 실패하거나, 시간을 넘기거나,
# 목록과 실제 테스트가 다르거나(빠짐·추가), 정확히 한 개가 통과하지 않으면 실패로 끝난다.
$ErrorActionPreference = 'Stop'

if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
  throw 'GitHub 호스티드 러너(일회용 VM)에서만 실행한다'
}
if (-not $env:GITHUB_RUN_ID -or -not $env:GITHUB_RUN_ATTEMPT) { throw '실행 ID가 비었다' }
$env:BIUM_DISPOSABLE_VM = '1'

# 환경 기록: 실패했을 때 원인(세션·권한·UAC)을 가리는 자료.
$me = [System.Diagnostics.Process]::GetCurrentProcess()
"세션 $($me.SessionId), 대화형 $([Environment]::UserInteractive), 사용자 $([Environment]::UserName)"
Get-ItemProperty -LiteralPath 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System' |
  Format-List EnableLUA, ConsentPromptBehaviorAdmin

# 테스트 폴더의 뿌리를 이번 실행에 새로 만든다(테스트는 이 폴더가 링크가 아닌 실제 폴더인지, 이번 실행의 것인지 확인한다).
$root = 'C:\bium-vm'
if (Test-Path -LiteralPath $root) { throw "${root}가 이미 있다" }
New-Item -ItemType Directory -Path $root | Out-Null
Set-Content -LiteralPath (Join-Path $root 'run-id') -Value "$env:GITHUB_RUN_ID-$env:GITHUB_RUN_ATTEMPT" -NoNewline

# 합성 패키지 만들기. 원본 폴더를 임시 폴더에 복사해 그 안에서 만든다(만든 파일이 체크아웃에 섞이지 않게).
$pkg = Join-Path $env:RUNNER_TEMP 'bium-vm-packages'
Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'uninstall-vm') -Destination $pkg -Recurse

# WiX Toolset 3.x: 설치 프로그램이 WIX 환경 변수(설치 폴더)를 남긴다. 없으면 알려진 설치 경로를 본다.
$wix = $env:WIX
if (-not $wix) { $wix = Join-Path ${env:ProgramFiles(x86)} 'WiX Toolset v3.14' }
$candle = Join-Path $wix 'bin\candle.exe'
$light = Join-Path $wix 'bin\light.exe'
$makensis = Join-Path ${env:ProgramFiles(x86)} 'NSIS\makensis.exe'
foreach ($tool in @($candle, $light, $makensis)) {
  if (-not (Test-Path -LiteralPath $tool)) { throw "도구가 없다: $tool" }
  "$tool $((Get-Item -LiteralPath $tool).VersionInfo.FileVersion)"
}
Push-Location $pkg
try {
  & $candle -nologo -arch x64 -out 'bium-vm-msi.wixobj' 'bium-vm-msi.wxs'
  if ($LASTEXITCODE -ne 0) { throw "candle 실패($LASTEXITCODE)" }
  & $light -nologo -out 'bium-vm.msi' 'bium-vm-msi.wixobj'
  if ($LASTEXITCODE -ne 0) { throw "light 실패($LASTEXITCODE)" }
  & $makensis /V2 'bium-vm-nsis.nsi'
  if ($LASTEXITCODE -ne 0) { throw "makensis 실패($LASTEXITCODE)" }
} finally {
  Pop-Location
}

# 설치(이 VM에서만). 실패하면 테스트를 시작하지 않는다.
$msiLog = Join-Path $env:RUNNER_TEMP 'bium-vm-msi-install.log'
$p = Start-Process -FilePath (Join-Path $env:SystemRoot 'System32\msiexec.exe') -Wait -PassThru `
  -ArgumentList @('/i', "`"$pkg\bium-vm.msi`"", '/qn', '/norestart', '/l*v', "`"$msiLog`"")
if ($p.ExitCode -ne 0) { Get-Content $msiLog -Tail 60; throw "MSI 설치 실패($($p.ExitCode))" }
$p = Start-Process -FilePath (Join-Path $pkg 'bium-vm-nsis-setup.exe') -ArgumentList '/S' -Wait -PassThru
if ($p.ExitCode -ne 0) { throw "NSIS 설치 실패($($p.ExitCode))" }
foreach ($key in @(
    'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{6286E56B-6565-4007-9F39-E2ABA1D0942B}',
    'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\BiumVmNsis')) {
  if (-not (Test-Path -LiteralPath $key)) { throw "설치 뒤 등록이 없다: $key" }
  Get-ItemProperty -LiteralPath $key | Format-List DisplayName, Publisher, UninstallString, InstallLocation, WindowsInstaller
}

$prefix = 'programs::vm_tests::'
$order = @(
  # 환경 기록과 두 등록이 계획되는지(아무것도 실행하지 않음).
  'vm_uninstall_environment_report',
  # MSI: 확인 창에서 "아니요" → 취소(1602), 제품과 등록이 남는다.
  'vm_msi_cancel_keeps_the_product',
  # MSI: "예" → 제거됨(코드 0, 등록·제품 없음, 설치 파일 없음).
  'vm_msi_uninstall_removes_the_product',
  # NSIS(셸 실행): 첫 프로세스만 기다려 "확인 필요" → 복사본이 지운 뒤 다시 확인 → 제거됨.
  'vm_nsis_uninstall_is_confirmed_by_recheck'
)
$timeoutMs = 180000

cargo test --locked --lib --features vm-tests --no-run
if ($LASTEXITCODE -ne 0) { throw '테스트 빌드 실패' }

$all = @(cargo test --locked --lib --features vm-tests -- --ignored --list)
if ($LASTEXITCODE -ne 0) { throw '테스트 목록 조회 실패' }
$listed = @($all |
  Where-Object { $_ -like "$prefix*: test" } |
  ForEach-Object { $_.Substring($prefix.Length) -replace ': test$', '' })
$diff = Compare-Object ($order | Sort-Object) ($listed | Sort-Object)
if ($diff) { throw "VM 테스트 목록이 다르다: $($diff | Out-String)" }

$passed = 0
foreach ($name in $order) {
  Write-Host "::group::$name"
  $out = Join-Path $env:RUNNER_TEMP "$name.out.txt"
  $err = Join-Path $env:RUNNER_TEMP "$name.err.txt"
  $p = Start-Process -FilePath cargo -NoNewWindow -PassThru `
    -RedirectStandardOutput $out -RedirectStandardError $err `
    -ArgumentList @('test', '--locked', '--lib', '--features', 'vm-tests', '--', "$prefix$name", '--exact', '--ignored', '--test-threads=1', '--nocapture')
  $null = $p.Handle # 이 값을 먼저 읽어 두어야 끝난 뒤 ExitCode를 받는다.
  $finished = $p.WaitForExit($timeoutMs)
  try {
    if (-not $finished) {
      try { $p.Kill($true) } catch { Write-Host "프로세스 종료 실패: $_" }
      $null = $p.WaitForExit(15000)
    }
  } finally {
    Get-Content $out, $err -ErrorAction SilentlyContinue
    # 테스트가 멈춰 끝까지 출력하지 못했어도 이미 쓴 제거 기록은 남긴다.
    Get-ChildItem -LiteralPath $root -Recurse -Filter 'uninstalls.jsonl' -ErrorAction SilentlyContinue |
      ForEach-Object { "--- $($_.FullName)"; Get-Content -LiteralPath $_.FullName }
    Write-Host '::endgroup::'
  }
  if (-not $finished -or $p.ExitCode -ne 0) {
    # 실패 진단: 이번 실행의 Windows Installer 로그(MsiLogging) 끝부분.
    Get-ChildItem -Path $env:TEMP -Filter 'MSI*.LOG' -ErrorAction SilentlyContinue |
      Sort-Object LastWriteTime | Select-Object -Last 2 |
      ForEach-Object { "--- $($_.FullName)"; Get-Content -LiteralPath $_.FullName -Tail 80 }
  }
  if (-not $finished) { throw "${name}: 시간 초과(${timeoutMs}ms)" }
  if ($p.ExitCode -ne 0) { throw "${name}: 실패(종료 코드 $($p.ExitCode))" }
  if (-not (Select-String -Path $out -Pattern 'test result: ok\. 1 passed; 0 failed; 0 ignored' -Quiet)) {
    throw "${name}: 정확히 한 개가 통과하지 않았다"
  }
  $passed++
}
if ($passed -ne $order.Count) { throw "통과 $passed / $($order.Count)" }
"VM 테스트 ${passed}개 통과"
