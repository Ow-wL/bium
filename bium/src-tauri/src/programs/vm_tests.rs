//! 3층: 실제 제거 프로그램 통합 테스트(v0.7 설계 7장). **GitHub Actions 일회용 VM에서만 실행한다.**
//!
//! 워크플로 스크립트(`bium/src-tauri/ci/uninstall-vm.ps1`)가 합성 MSI·NSIS 패키지를 만들어 그 VM에 시스템 전체로
//! 설치한 뒤 이 테스트를 하나씩 따로 프로세스로 부른다. 테스트는 비움의 제품 경로(목록 → 준비 → 토큰 → 기록 →
//! 실행 → 대기 → 관찰·판정 → 다시 확인)로 실제 제거 프로그램을 실행한다. 비움 코드는 레지스트리나 파일을 직접 바꾸지
//! 않는다(지우는 것은 제거 프로그램이다).
//!
//! 사용자 PC에서 돌지 않게 세 겹으로 막는다(v0.5 VM 테스트와 같다).
//! 1. 이 모듈은 `vm-tests` 기능을 켠 시험 빌드에만 들어간다.
//! 2. 모두 `#[ignore]`라 `--ignored`로 골라 불러야 돈다.
//! 3. 불려도 `BIUM_DISPOSABLE_VM=1`과 GitHub 호스티드 러너 표시가 모두 있어야 하고, 스크립트가 이번 실행에 새로
//!    만든 `C:\bium-vm`이 있어야 한다. 그리고 실행 대상은 이 테스트 전용 합성 패키지(이름·게시자·제품 코드)뿐이다.
//!
//! - 범위: 서비스(`ProgramService`)와 작업(`job`) 함수부터 아래다. Tauri 명령 감싸개와 화면은 들어가지 않는다.
//!   러너는 UAC가 꺼진 관리자 계정이라 비움 자신이 관리자 권한이다. 제품은 이때 제거를 막으므로(U6), 테스트는
//!   관리자 아님(`elevated: false`)으로 넘겨 그 막음을 건너뛴다. 비움 설치 폴더(`self_dir`)는 없음으로 넘긴다
//!   (테스트 실행 파일은 설치본이 아니다. "비움 자신" 막음은 1·2층 테스트가 본다). UAC 창은 여기서 볼 수 없어
//!   손 확인(설계 8장)에서 본다.
//! - `msiexec /x`는 "이 제품을 제거하시겠습니까?" 확인 창을 띄운다. 사용자가 누르는 대신, 이번 실행이 띄운
//!   프로세스(`invoked` 기록의 PID)의 그 창이 정확히 하나일 때만 답을 보낸다. 이 창은 메시지 상자가 아니라
//!   `msiexec`의 대화 상자다(VM 실행에서 본 구조: `#32770`, 단추 3001 "&Yes"·3002 "&No", 본문 3000).
//! - 실행 직전마다 대상이 합성 패키지인지(뷰·제품 코드·실행 파일·인수) 다시 대조한다.

use super::job::{self, LogStatus, RunError};
use super::outcome::{Children, JobResult, MsiState, Outcome, RegState, Verdict};
use super::plan::{self, PlanView};
use super::registry::{self, KeyRead, Source};
use super::{Prepared, ProgramRow, ProgramService, View};
use serde_json::Value;
use std::ffi::OsStr;
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// 테스트 폴더의 뿌리. 워크플로 스크립트가 실행마다 새로 만든다.
const WORK: &str = r"C:\bium-vm";

/// 합성 MSI(`ci/uninstall-vm/bium-vm-msi.wxs`).
const MSI_NAME: &str = "Bium VM Test MSI";
const MSI_CODE: &str = "{6286E56B-6565-4007-9F39-E2ABA1D0942B}";
const MSI_PAYLOAD: &str = r"C:\Program Files\BiumVmMsi\payload.txt";
/// 합성 NSIS(`ci/uninstall-vm/bium-vm-nsis.nsi`).
const NSIS_NAME: &str = "Bium VM Test NSIS";
const NSIS_KEY: &str = "BiumVmNsis";
const NSIS_DIR: &str = r"C:\Program Files\BiumVmNsis";
const PUBLISHER: &str = "Bium CI";

/// MSI 결과 코드: 사용자가 취소함.
const MSI_USER_EXIT: u32 = 1602;

/// 일회용 VM이 아니면 즉시 실패한다. 모든 테스트가 맨 먼저 부른다.
fn require_disposable_vm() {
    let is = |key: &str, value: &str| std::env::var(key).is_ok_and(|v| v == value);
    assert!(
        is("BIUM_DISPOSABLE_VM", "1")
            && is("GITHUB_ACTIONS", "true")
            && is("RUNNER_ENVIRONMENT", "github-hosted"),
        "실제 제거 프로그램을 실행하는 테스트다. GitHub Actions 일회용 VM에서 BIUM_DISPOSABLE_VM=1로만 실행한다"
    );
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    let root = Path::new(WORK);
    let meta = fs::symlink_metadata(root).expect("C:\\bium-vm이 없다(워크플로 스크립트가 만든다)");
    assert!(
        meta.is_dir() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "C:\\bium-vm이 링크가 아닌 폴더가 아니다"
    );
    let marker = fs::read_to_string(root.join("run-id")).expect("실행 표식");
    let var = |key: &str| {
        let value = std::env::var(key).unwrap_or_default();
        assert!(!value.is_empty(), "{key}가 비었다");
        value
    };
    let run = format!("{}-{}", var("GITHUB_RUN_ID"), var("GITHUB_RUN_ATTEMPT"));
    assert_eq!(marker.trim(), run, "이번 실행이 만든 폴더가 아니다");
}

/// 테스트 하나의 상태: 실제 `Uninstall` 3곳을 읽는 서비스와 이 테스트의 기록 폴더.
struct Vm {
    service: Arc<ProgramService>,
    sources: Vec<Source>,
    /// 이 테스트의 폴더(`C:\bium-vm\<이름>`).
    dir: PathBuf,
    log: PathBuf,
}

impl Vm {
    fn new(name: &str) -> Self {
        require_disposable_vm();
        let dir = Path::new(WORK).join(name);
        assert!(!dir.exists(), "이전에 남은 폴더: {}", dir.display());
        fs::create_dir(&dir).unwrap();
        Vm {
            service: Arc::new(ProgramService::default()),
            sources: registry::production_sources(),
            log: dir.join("log"),
            dir,
        }
    }

    /// 목록을 새로 읽고 이 이름·게시자의 합성 패키지 행을 찾는다(정확히 하나여야 한다).
    fn row(&self, name: &str) -> (u64, ProgramRow) {
        let list = self.service.list(&self.sources, None, false);
        assert!(
            list.unreadable.is_empty(),
            "읽지 못한 곳: {:?}",
            list.unreadable
        );
        let rows: Vec<ProgramRow> = list
            .items
            .into_iter()
            .filter(|row| row.name == name && row.publisher.as_deref() == Some(PUBLISHER))
            .collect();
        assert_eq!(rows.len(), 1, "{name} 등록: {rows:?}");
        (list.generation, rows.into_iter().next().unwrap())
    }

    /// 준비해 실행 계획을 받는다(관리자 막음만 건너뛴다, 맨 위 설명).
    fn plan(&self, name: &str) -> PlanView {
        let (generation, row) = self.row(name);
        assert!(row.block.is_none(), "막힌 항목: {row:?}");
        match self
            .service
            .prepare(generation, row.id, "main", &plan::SystemProbe, None, false)
            .expect("준비")
        {
            Prepared::Plan(view) => view,
            other => panic!("{name}: 실행 계획이 아니다: {other:?}"),
        }
    }

    /// 합성 MSI의 계획이고 기대한 명령인지 대조한다(실행 직전마다).
    fn msi_plan(&self) -> PlanView {
        let view = self.plan(MSI_NAME);
        println!("MSI 계획: {view:?}");
        assert_eq!(view.view, View::Hklm64);
        assert_eq!(view.product_code.as_deref(), Some(MSI_CODE));
        assert!(
            view.exe
                .to_ascii_lowercase()
                .ends_with(r"\system32\msiexec.exe"),
            "{}",
            view.exe
        );
        assert_eq!(view.args, format!("/x {MSI_CODE} /norestart"));
        assert!(view.may_elevate);
        view
    }

    /// 합성 NSIS의 계획이고 기대한 실행 파일인지 대조한다(실행 직전마다).
    fn nsis_plan(&self) -> PlanView {
        let view = self.plan(NSIS_NAME);
        println!("NSIS 계획: {view:?}");
        assert_eq!(view.view, View::Hklm64);
        assert_eq!(view.product_code, None);
        assert_eq!(view.exe, format!(r"{NSIS_DIR}\uninst.exe"));
        assert_eq!(view.args, "");
        assert!(view.may_elevate);
        assert!(
            matches!(self.key(View::Hklm64, NSIS_KEY), KeyRead::Present(_)),
            "NSIS 등록 키 이름"
        );
        view
    }

    /// 확인 창의 토큰으로 실행해 판정까지 받는다. 기록 줄에서 작업 ID를 꺼내 함께 돌려준다.
    fn run(&self, view: &PlanView) -> (Outcome, String) {
        let ticket = job::begin(&self.service, &view.token, "main", false).expect("슬롯");
        let journal = job::prepare(&ticket, &self.log, &plan::SystemProbe, None, &self.sources)
            .expect("기록·재확인");
        let started = Instant::now();
        let outcome = job::run(ticket, journal, &plan::SystemProbe, |event| {
            println!("알림: {}", serde_json::to_string(&event).unwrap());
        });
        println!(
            "판정({:.1}초): {}",
            started.elapsed().as_secs_f32(),
            serde_json::to_string(&outcome).unwrap()
        );
        let job = self.lines()[0]["job"].as_str().unwrap().to_string();
        (outcome, job)
    }

    fn recheck(&self, job: &str) -> Result<Outcome, RunError> {
        job::recheck(
            &self.service,
            job,
            &self.log,
            &plan::SystemProbe,
            &self.sources,
        )
    }

    fn lines(&self) -> Vec<Value> {
        let text = fs::read_to_string(self.log.join("uninstalls.jsonl")).unwrap_or_default();
        for line in text.lines() {
            println!("기록: {line}");
        }
        text.lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    /// 등록 키의 지금 상태(읽기만).
    fn key(&self, view: View, key_name: &str) -> KeyRead {
        let source = self.sources.iter().find(|s| s.view == view).unwrap();
        registry::read_key(source, OsStr::new(key_name))
    }
}

fn phases(lines: &[Value]) -> Vec<&str> {
    lines.iter().map(|l| l["phase"].as_str().unwrap()).collect()
}

fn exited(code: u32) -> JobResult {
    JobResult::Exited {
        code: Some(code),
        children: Children::Finished,
    }
}

/// 이 테스트가 띄운 `msiexec`의 확인 창에 답한다.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Answer {
    Yes,
    No,
}

/// 백그라운드에서 `msiexec.exe` 프로세스의 예·아니요 대화 상자를 찾아 정해진 답을 보낸다.
struct Responder {
    stop: Arc<AtomicBool>,
    /// 끝나면 답한 대화 상자의 "제목: 본문" 목록.
    thread: Option<JoinHandle<Vec<String>>>,
}

impl Responder {
    /// `log`는 이 테스트의 기록 폴더. `invoked` 줄의 PID가 나오면 그 프로세스의 창만 본다.
    fn start(answer: Answer, log: &Path) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let log = log.join("uninstalls.jsonl");
        let thread = std::thread::spawn(move || {
            let mut answered: Vec<isize> = Vec::new();
            let mut dialogs = Vec::new();
            let mut pid = None;
            let mut reported = false;
            let started = Instant::now();
            let mut next_dump = Duration::from_secs(5);
            while !flag.load(Ordering::SeqCst) {
                if pid.is_none() {
                    pid = invoked_pid(&log);
                    if let Some(pid) = pid {
                        println!("응답 대상 PID {pid}");
                    }
                }
                if let Some(pid) = pid {
                    let windows: Vec<win::Window> = win::yes_no_dialogs()
                        .into_iter()
                        .filter(|w| !answered.contains(&w.handle))
                        .collect();
                    if !reported && !windows.is_empty() {
                        reported = true;
                        for w in &windows {
                            println!(
                                "예·아니요 대화 상자 후보: PID {} {:?}, 제목 {:?}, 본문 {:?}",
                                w.pid, w.image, w.title, w.text
                            );
                        }
                    }
                    // 답할 창을 아직 못 찾았으면 진단용으로 창 구조를 한 번씩 남긴다(5초, 20초, 60초).
                    if answered.is_empty() && started.elapsed() >= next_dump {
                        println!("--- {}초: 창 목록", started.elapsed().as_secs());
                        for line in win::describe(pid) {
                            println!("{line}");
                        }
                        next_dump = match next_dump.as_secs() {
                            5 => Duration::from_secs(20),
                            20 => Duration::from_secs(60),
                            _ => Duration::MAX,
                        };
                    }
                    let ours: Vec<&win::Window> = windows.iter().filter(|w| w.pid == pid).collect();
                    match ours.as_slice() {
                        [] => {}
                        [window] => {
                            answered.push(window.handle);
                            println!("PID {pid}의 대화 상자에 {answer:?}");
                            win::answer(window.handle, answer == Answer::Yes);
                            dialogs.push(format!("{}: {}", window.title, window.text));
                        }
                        many => panic!("이번 실행의 예·아니요 대화 상자가 {}개다", many.len()),
                    }
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            dialogs
        });
        Responder {
            stop,
            thread: Some(thread),
        }
    }

    fn finish(mut self) -> Vec<String> {
        self.stop.store(true, Ordering::SeqCst);
        self.thread.take().unwrap().join().unwrap()
    }
}

/// 기록의 `invoked` 줄에서 실행한 프로세스 ID를 읽는다(기록은 다른 프로세스가 읽기를 허용해 연다).
fn invoked_pid(log: &Path) -> Option<u32> {
    let text = fs::read_to_string(log).ok()?;
    text.lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|line| line["phase"] == "invoked")
        .and_then(|line| line["pid"].as_u64())
        .and_then(|pid| u32::try_from(pid).ok())
}

impl Drop for Responder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

/// 창 찾기와 답 보내기. 읽기(창 목록·제목·프로세스 이름)와 대화 상자 단추 명령 보내기만 한다.
mod win {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HWND, LPARAM};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    /// `msiexec /x` 확인 창의 컨트롤 ID(Actions 실행 50095492584에서 본 값. 메시지 상자의 `IDYES`·`IDNO`가 아니다).
    const CONFIRM_BODY: i32 = 3000;
    const CONFIRM_YES: i32 = 3001;
    const CONFIRM_NO: i32 = 3002;

    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumChildWindows, EnumWindows, GetClassNameW, GetDlgCtrlID, GetDlgItem, GetWindowTextW,
        GetWindowThreadProcessId, IsWindowVisible, PostMessageW, SMTO_ABORTIFHUNG,
        SendMessageTimeoutW, WM_COMMAND, WM_GETTEXT,
    };

    pub struct Window {
        pub handle: isize,
        pub pid: u32,
        pub image: Option<String>,
        pub title: String,
        pub text: String,
    }

    unsafe extern "system" fn collect(hwnd: HWND, list: LPARAM) -> i32 {
        unsafe { (*(list as *mut Vec<isize>)).push(hwnd as isize) };
        1
    }

    /// 최상위 창 제목(같은 프로세스가 아니어도 `GetWindowTextW`로 읽힌다).
    fn text_of(hwnd: HWND) -> String {
        let mut buf = [0u16; 512];
        let n = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }

    /// 다른 프로세스의 컨트롤 글자는 `WM_GETTEXT`로 읽는다(응답이 없으면 1초 뒤 포기).
    fn control_text(hwnd: HWND) -> String {
        let mut buf = [0u16; 1024];
        let mut copied = 0usize;
        let ok = unsafe {
            SendMessageTimeoutW(
                hwnd,
                WM_GETTEXT,
                buf.len(),
                buf.as_mut_ptr() as LPARAM,
                SMTO_ABORTIFHUNG,
                1000,
                &mut copied,
            )
        };
        if ok == 0 {
            return String::new();
        }
        String::from_utf16_lossy(&buf[..copied.min(buf.len())])
    }

    fn class_of(hwnd: HWND) -> String {
        let mut buf = [0u16; 256];
        let n = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }

    fn image_name(pid: u32) -> Option<String> {
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if process.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = unsafe {
            QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len)
        };
        unsafe { CloseHandle(process) };
        (ok != 0).then(|| String::from_utf16_lossy(&buf[..len as usize]))
    }

    /// 보이는 최상위 대화 상자(`#32770`) 중 `msiexec` 확인 창 구조(본문·예·아니요 단추 ID, 단추 글자 있음)인 것과
    /// 그 프로세스.
    pub fn yes_no_dialogs() -> Vec<Window> {
        let mut handles: Vec<isize> = Vec::new();
        unsafe { EnumWindows(Some(collect), &mut handles as *mut Vec<isize> as LPARAM) };
        let mut found = Vec::new();
        for handle in handles {
            let hwnd = handle as HWND;
            if unsafe { IsWindowVisible(hwnd) } == 0 || class_of(hwnd) != "#32770" {
                continue;
            }
            let mut pid = 0;
            unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
            let item = |id: i32| unsafe { GetDlgItem(hwnd, id) };
            let labelled = |id: i32| {
                let button = item(id);
                !button.is_null()
                    && class_of(button) == "Button"
                    && !control_text(button).is_empty()
            };
            let body = item(CONFIRM_BODY);
            if !body.is_null() && labelled(CONFIRM_YES) && labelled(CONFIRM_NO) {
                found.push(Window {
                    handle,
                    pid,
                    image: image_name(pid),
                    title: text_of(hwnd),
                    text: control_text(body),
                });
            }
        }
        found
    }

    /// 진단: 보이는 최상위 창 전부(프로세스·클래스·제목)와, `pid`의 최상위 창(보이지 않는 것 포함)의 자식 컨트롤.
    pub fn describe(pid: u32) -> Vec<String> {
        let mut handles: Vec<isize> = Vec::new();
        unsafe { EnumWindows(Some(collect), &mut handles as *mut Vec<isize> as LPARAM) };
        let mut lines = Vec::new();
        for handle in handles {
            let hwnd = handle as HWND;
            let mut owner = 0;
            unsafe { GetWindowThreadProcessId(hwnd, &mut owner) };
            let visible = unsafe { IsWindowVisible(hwnd) } != 0;
            if !visible && owner != pid {
                continue;
            }
            let image = image_name(owner).unwrap_or_default();
            let file = image.rsplit('\\').next().unwrap_or("").to_string();
            lines.push(format!(
                "창 {handle:#x} PID {owner} {file} 보임 {visible} 클래스 {:?} 제목 {:?}",
                class_of(hwnd),
                text_of(hwnd)
            ));
            if owner == pid {
                let mut children: Vec<isize> = Vec::new();
                unsafe {
                    EnumChildWindows(
                        hwnd,
                        Some(collect),
                        &mut children as *mut Vec<isize> as LPARAM,
                    )
                };
                for child in children {
                    let child = child as HWND;
                    lines.push(format!(
                        "    자식 ID {} 클래스 {:?} 글자 {:?} 보임 {}",
                        unsafe { GetDlgCtrlID(child) },
                        class_of(child),
                        control_text(child),
                        unsafe { IsWindowVisible(child) } != 0
                    ));
                }
            }
        }
        lines
    }

    /// 확인 창에 예나 아니요 단추를 누른 것과 같은 알림(`BN_CLICKED`, 단추 창 포함)을 보낸다.
    pub fn answer(handle: isize, yes: bool) {
        let hwnd = handle as HWND;
        let id = if yes { CONFIRM_YES } else { CONFIRM_NO };
        let button = unsafe { GetDlgItem(hwnd, id) };
        // WPARAM: 아래 16비트 = 컨트롤 ID, 위 16비트 = 알림 코드(BN_CLICKED = 0).
        let ok = unsafe { PostMessageW(hwnd, WM_COMMAND, id as usize, button as LPARAM) };
        assert_ne!(
            ok,
            0,
            "대화 상자에 답을 보내지 못했다(오류 {})",
            unsafe { GetLastError() }
        );
    }
}

/// 환경 기록과 두 합성 패키지가 계획되는지 본다(아무것도 실행하지 않는다).
#[test]
#[ignore = "일회용 VM 전용(ci/uninstall-vm.ps1)"]
fn vm_uninstall_environment_report() {
    let vm = Vm::new("environment");
    println!("비움 관리자 권한: {}", plan::is_elevated());
    let list = vm.service.list(&vm.sources, None, false);
    println!("목록 {}개, 건너뜀 {}", list.items.len(), list.skipped);

    vm.msi_plan();
    vm.nsis_plan();
    assert!(Path::new(MSI_PAYLOAD).exists(), "MSI 설치 파일");
    assert!(
        Path::new(NSIS_DIR).join("payload.txt").exists(),
        "NSIS 설치 파일"
    );
}

/// MSI 확인 창에서 "아니요": 취소(1602)로 판정하고 제품·등록이 남는다.
#[test]
#[ignore = "일회용 VM 전용(ci/uninstall-vm.ps1)"]
fn vm_msi_cancel_keeps_the_product() {
    let vm = Vm::new("msi-cancel");
    let view = vm.msi_plan();
    assert!(Path::new(MSI_PAYLOAD).exists(), "실행 전 설치 파일");
    let responder = Responder::start(Answer::No, &vm.log);
    let (outcome, job) = vm.run(&view);
    let dialogs = responder.finish();
    assert_eq!(dialogs.len(), 1, "확인 창 하나에 답했다: {dialogs:?}");
    assert_eq!(outcome.result, exited(MSI_USER_EXIT));
    assert_eq!(outcome.verdict, Verdict::Cancelled);
    assert_eq!(outcome.observation.registry, RegState::Present);
    assert_eq!(outcome.observation.msi, Some(MsiState::Installed));
    assert!(Path::new(MSI_PAYLOAD).exists(), "설치 파일이 남아 있다");
    // 취소는 다시 확인으로 바꾸지 않는다.
    assert_eq!(vm.recheck(&job).unwrap().verdict, Verdict::Cancelled);
    let lines = vm.lines();
    assert_eq!(
        phases(&lines),
        ["intent", "invoked", "observed", "observed"]
    );
    assert_eq!(lines[1]["started"], true);
    assert_eq!(lines[1]["tracksChildren"], false, "셸 실행은 첫 프로세스만");
}

/// MSI 확인 창에서 "예": 제거됨(코드 0, 등록·제품·설치 파일 없음).
#[test]
#[ignore = "일회용 VM 전용(ci/uninstall-vm.ps1)"]
fn vm_msi_uninstall_removes_the_product() {
    let vm = Vm::new("msi-remove");
    let view = vm.msi_plan();
    assert!(Path::new(MSI_PAYLOAD).exists(), "실행 전 설치 파일");
    let responder = Responder::start(Answer::Yes, &vm.log);
    let (outcome, _) = vm.run(&view);
    let dialogs = responder.finish();
    assert_eq!(dialogs.len(), 1, "확인 창 하나에 답했다: {dialogs:?}");
    assert_eq!(outcome.result, exited(0));
    assert_eq!(outcome.observation.registry, RegState::Absent);
    assert_eq!(outcome.observation.msi, Some(MsiState::NotInstalled));
    assert_eq!(outcome.verdict, Verdict::Removed);
    assert!(!Path::new(MSI_PAYLOAD).exists(), "설치 파일이 지워졌다");
    let lines = vm.lines();
    assert_eq!(phases(&lines), ["intent", "invoked", "observed"]);
    assert_eq!(lines[0]["msi"]["productCode"], MSI_CODE, "{}", lines[0]);
    assert_eq!(lines[2]["verdict"], "removed");
    assert_eq!(
        job::log_status(&vm.service, &vm.log, &vm.sources),
        LogStatus::Ready { recovered: 0 }
    );
}

/// NSIS(셸 실행): 제거 프로그램은 자기 복사본을 띄우고 곧바로 끝난다. 비움은 첫 프로세스만 기다리므로 처음 판정은
/// "확인 필요"이고(설계 9장), 복사본이 등록을 지운 뒤 다시 확인하면 "제거됨"이 된다. 순서를 매번 같게 하려고
/// 합성 제거 프로그램의 복사본은 이 테스트가 신호 파일(`C:\bium-vm\nsis\go`)을 만들 때까지 지우지 않는다.
#[test]
#[ignore = "일회용 VM 전용(ci/uninstall-vm.ps1)"]
fn vm_nsis_uninstall_is_confirmed_by_recheck() {
    let vm = Vm::new("nsis");
    let view = vm.nsis_plan();
    let payload = Path::new(NSIS_DIR).join("payload.txt");
    assert!(payload.exists(), "실행 전 설치 파일");
    let (outcome, job) = vm.run(&view);
    assert_eq!(outcome.result, exited(0));
    assert_eq!(outcome.observation.registry, RegState::Present);
    assert_eq!(outcome.verdict, Verdict::NotConfirmed);
    fs::write(vm.dir.join("go"), b"go").unwrap();

    // 복사본이 지울 때까지 기다린다(읽기만).
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        match vm.key(View::Hklm64, NSIS_KEY) {
            KeyRead::Absent => break,
            _ if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(500)),
            other => panic!("60초 안에 등록이 사라지지 않았다: {other:?}"),
        }
    }
    let after = vm.recheck(&job).unwrap();
    assert_eq!(after.observation.registry, RegState::Absent);
    assert_eq!(after.verdict, Verdict::Removed);
    assert!(!payload.exists(), "설치 파일이 지워졌다");
    let lines = vm.lines();
    assert_eq!(
        phases(&lines),
        ["intent", "invoked", "observed", "observed"]
    );
    assert_eq!(lines[1]["tracksChildren"], false);
    assert_eq!(lines[3]["recheck"], true);
    assert_eq!(lines[3]["verdict"], "removed");
}
