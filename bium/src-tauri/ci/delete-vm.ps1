# 삭제(v0.5)의 실제 휴지통 통합 테스트(설계 9장 3층)를 부른다. GitHub Actions 일회용 VM에서만 실행한다.
# 실제 휴지통에 파일을 보내고 휴지통 설정(HKCU 레지스트리)을 바꾸므로 사용자 PC에서 실행하지 않는다.
#
# 테스트를 하나씩 따로 프로세스로, 아래 순서대로 부른다. Shell이 휴지통 설정을 프로세스 안에 기억할 수 있어서
# 설정을 바꾸는 테스트끼리 섞이지 않게 하려는 것이다. 하나라도 실패하거나, 시간을 넘기거나,
# 목록과 실제 테스트가 다르거나(빠짐·추가), 정확히 한 개가 통과하지 않으면 실패로 끝난다.
$ErrorActionPreference = 'Stop'

if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
  throw 'GitHub 호스티드 러너(일회용 VM)에서만 실행한다'
}
$env:BIUM_DISPOSABLE_VM = '1'

# 테스트 폴더의 뿌리를 이번 실행에 새로 만든다(테스트는 이 폴더가 링크가 아닌 실제 폴더인지 확인한다).
$root = 'C:\bium-vm'
if (Test-Path -LiteralPath $root) { throw "${root}가 이미 있다" }
New-Item -ItemType Directory -Path $root | Out-Null
# 이번 실행의 표식. 테스트는 이 값이 지금 실행과 같은지 확인한다(지난 실행의 폴더를 거절).
Set-Content -LiteralPath (Join-Path $root 'run-id') -Value "$env:GITHUB_RUN_ID-$env:GITHUB_RUN_ATTEMPT" -NoNewline

# 러너(Windows Server)는 클라우드 파일 필터(CldFlt)가 어느 볼륨에도 붙어 있지 않아, 동기화 폴더 조회가
# 0x80070001로 실패하고 앱은 모든 파일을 "동기화 폴더인지 확인할 수 없음"으로 막는다(앱의 의도된 동작).
# 사용자 PC처럼 필터를 C:에 붙인 뒤 시험한다(관리자 권한의 일회용 VM이라 가능). 앱 코드는 바꾸지 않는다.
fltmc attach CldFlt C:
if ($LASTEXITCODE -ne 0) { throw "CldFlt를 C:에 붙이지 못했다(종료 코드 $LASTEXITCODE)" }
fltmc instances -f CldFlt

# 보통 테스트(실제 휴지통을 쓰지 않음)도 같은 러너 환경에서 먼저 확인한다. 릴리즈 작업도 같은 테스트를 돈다.
cargo test --locked
if ($LASTEXITCODE -ne 0) { throw '보통 테스트 실패' }

$prefix = 'delete::recycle::vm_tests::'
$order = @(
  # 환경 기록(아무것도 바꾸지 않음). 뒤 시나리오가 실패했을 때 원인을 가리는 자료.
  'vm_environment_report',
  'vm_plain_file_is_recycled',
  'vm_one_of_three_in_use',
  'vm_alias_drive_is_blocked_before_the_shell',
  'vm_target_swapped_before_the_shell_call',
  'vm_parent_swapped_for_a_junction_before_the_shell_call',
  # v0.6 중복 정리: 남길 파일 핸들을 쥔 채 옮기기, 첫 이동 뒤 남길 파일의 상위 폴더 이름 바꾸기.
  'vm_dup_group_cleanup',
  'vm_dup_keep_parent_renamed_after_first_move',
  # 앞 두 시나리오가 옮긴 항목을 되살린다. 휴지통 설정을 바꾸는 시나리오보다 먼저 한다(한도를 줄이면 오래된 항목이 비워질 수 있다).
  'vm_restore_first_batch',
  'vm_nuke_on_delete_is_blocked_before_the_shell',
  'vm_max_capacity_blocks_bigger_files_and_keeps_the_boundary_safe',
  'vm_recycle_bin_size_policy_is_blocked_before_the_shell',
  'vm_no_recycle_files_policy_is_blocked_before_the_shell',
  # 위 설정 시나리오에서 옮겨진 것(경계값 파일, 정책 관측)이 있으면 되살린다. 한도 초과 시나리오와 섞이지 않게.
  'vm_restore_settings_batch',
  'vm_adding_to_an_overfull_bin_still_recycles',
  # 한도 초과 시나리오가 옮긴 3개를 되살린다.
  'vm_restore_last_batch'
)
# 한 테스트가 대화 상자 등으로 멈추면 끝내고 실패로 본다.
$timeoutMs = 180000

cargo test --locked --lib --features vm-tests --no-run
if ($LASTEXITCODE -ne 0) { throw '테스트 빌드 실패' }

# 목록 대조: 이 스크립트가 부르지 않는 VM 테스트나, 없어진 테스트가 있으면 멈춘다.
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
      # 시간 초과: cargo와 테스트 실행 파일(자식)까지 끝내고, 끝날 때까지 잠깐 기다린다.
      try { $p.Kill($true) } catch { Write-Host "프로세스 종료 실패: $_" }
      $null = $p.WaitForExit(15000)
    }
  } finally {
    Get-Content $out, $err -ErrorAction SilentlyContinue
    Write-Host '::endgroup::'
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
