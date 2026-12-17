//! 제거 프로그램 실행과 대기(v0.7 설계 U6, 3.1). **앱에서 다른 프로그램을 실행하는 곳은 이 파일 하나다**
//! (`delete` 아래 소스 검사 테스트가 확인한다).
//!
//! - HKCU 등록(`Launch::CurrentUser`): `CreateProcessW`로 **현재 권한에서만** 실행한다. 실행 파일은 검증한 절대 경로를
//!   `lpApplicationName`으로 넘겨 검색 경로를 타지 않는다. 프로세스를 일시 정지로 만들어 작업 개체(Job Object)에 넣은 뒤
//!   재개하므로, 그 프로세스가 띄운 프로세스(NSIS·Inno의 임시 복사본 등)도 같은 작업 개체에 들어가 함께 기다릴 수 있다.
//!   작업 개체에는 "닫으면 모두 끝내기"를 걸지 않는다: 비움이 꺼져도 제거 프로그램은 계속 돈다.
//!   관리자 권한이 필요하다고 거절되면(740) 실행하지 않는다.
//! - HKLM 등록(`Launch::Shell`): `ShellExecuteExW`(동사 `open`)로 실행한다. 실행 파일 매니페스트가 요구하면 Windows가
//!   그 프로그램에만 UAC 창을 띄운다. `runas`로 강제로 올리지 않는다. 받은 프로세스 핸들만 기다린다(권한이 오른
//!   프로세스는 작업 개체에 넣을 수 없다).
//!
//! 실행 순서: `ready`(작업 개체·COM 준비) → 부르는 쪽이 실행 파일을 열어 쥔 채 마지막 확인 → `start` → 쥔 파일을 놓음.
//! 준비를 먼저 하는 것은 마지막 확인과 실행 사이를 짧게 하려는 것이다.

use super::outcome::{Children, JobResult, NotStartedReason};
use super::plan::{Launch, Plan};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// 실행 준비를 마친 것(현재 사용자 실행은 작업 개체, 셸 실행은 이 스레드의 STA COM).
pub struct Ready(imp::Ready);

/// 실행한 것. 버리면 프로세스 핸들이 닫힌다(프로세스는 계속 돈다).
pub struct Launched {
    imp: imp::Launched,
    pub pid: Option<u32>,
    /// 작업 개체로 자식 프로세스까지 기다리는지(현재 사용자 실행에서 작업 개체를 만들고 넣는 데 성공했을 때).
    pub tracks_children: bool,
}

/// 기다림이 끝난 뒤에도 남겨 두는 작업 개체. "다시 확인"이 그 안의 프로세스가 이제 끝났는지 다시 본다.
pub struct Tracker(imp::Owned);

impl std::fmt::Debug for Tracker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Tracker")
    }
}

impl Tracker {
    pub fn children(&self) -> Children {
        match imp::active_processes(&self.0) {
            Some(0) => Children::Finished,
            Some(_) => Children::NotWaited,
            None => Children::Unknown,
        }
    }
}

/// 계획에 맞게 실행을 준비한다. 셸 실행에서 COM을 초기화하지 못하면 실행하지 않는다.
/// 이 스레드에서 `start`까지 불러야 한다(COM은 스레드 단위다).
pub fn ready(plan: &Plan) -> Result<Ready, JobResult> {
    Ok(Ready(match plan.launch {
        Launch::CurrentUser => imp::Ready::Process {
            job: imp::new_job(),
        },
        Launch::Shell => imp::Ready::Shell(imp::Com::init()?),
    }))
}

impl Ready {
    /// 실행한다. 실패하면 그 작업 결과(`NotStarted`·`ElevationDeclined`)를 돌려준다.
    /// 부르는 쪽이 실행 파일을 쥔 채 바로 앞에서 다시 확인했다고 본다.
    pub fn start(self, plan: &Plan) -> Result<Launched, JobResult> {
        let launched = match self.0 {
            imp::Ready::Process { job } => imp::create_process(plan, job),
            // COM은 이 함수가 끝날 때(셸 실행이 끝난 뒤) 해제한다.
            imp::Ready::Shell(_com) => imp::shell_execute(plan),
        }?;
        let pid = launched.pid();
        let tracks_children = launched.has_job();
        Ok(Launched {
            imp: launched,
            pid,
            tracks_children,
        })
    }
}

/// 간격마다 끝났는지 본다. 첫 프로세스가 끝났는데 작업 개체에 프로세스가 남아 있으면 `children()`을 한 번 부르고,
/// 그 뒤 `stop`이 켜지면 더 기다리지 않는다(제거 프로그램을 끝내지는 않는다). 이미 얻은 종료 코드는 잃지 않는다.
/// 작업 개체가 있으면 "다시 확인"을 위해 함께 돌려준다.
pub fn wait(
    launched: Launched,
    stop: &AtomicBool,
    mut children: impl FnMut(),
) -> (JobResult, Option<Tracker>) {
    const TICK: Duration = Duration::from_millis(250);
    let imp::Launched {
        process,
        job,
        wanted_job,
    } = launched.imp;
    let Some(process) = process else {
        return (JobResult::NoHandle, None);
    };
    let code = match imp::wait_process(&process, TICK) {
        Ok(code) => code,
        Err(()) => return (JobResult::WaitFailed, job.map(Tracker)),
    };
    let Some(job) = job else {
        // 셸 실행은 원래 첫 프로세스만 추적한다. 현재 사용자 실행인데 작업 개체를 만들거나 넣지 못했으면 자식이
        // 끝났는지 모른다(제거됨으로 확정하지 않는다).
        let children = if wanted_job {
            Children::Unknown
        } else {
            Children::Finished
        };
        return (JobResult::Exited { code, children }, None);
    };
    let mut told = false;
    let children_state = loop {
        match imp::active_processes(&job) {
            Some(0) => break Children::Finished,
            Some(_) => {
                if !told {
                    told = true;
                    children();
                }
                if stop.load(Ordering::SeqCst) {
                    break Children::NotWaited;
                }
                std::thread::sleep(TICK);
            }
            None => break Children::Unknown,
        }
    };
    (
        JobResult::Exited {
            code,
            children: children_state,
        },
        Some(Tracker(job)),
    )
}

mod imp {
    use super::{JobResult, NotStartedReason, Plan};
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::time::Duration;
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_CANCELLED, ERROR_ELEVATION_REQUIRED, GetLastError, HANDLE,
        WAIT_OBJECT_0, WAIT_TIMEOUT,
    };
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
        JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
        QueryInformationJobObject, SetInformationJobObject,
    };
    use windows_sys::Win32::System::Threading::{
        CREATE_SUSPENDED, CreateProcessW, GetExitCodeProcess, GetProcessId, PROCESS_INFORMATION,
        ResumeThread, STARTUPINFOW, TerminateProcess, WaitForSingleObject,
    };
    use windows_sys::Win32::UI::Shell::{
        SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
        ShellExecuteExW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    fn wide(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(Some(0)).collect()
    }

    /// 닫을 핸들. 한 번만 닫는다.
    pub struct Owned(HANDLE);
    // SAFETY: 커널 개체 핸들은 어느 스레드에서 써도 되고, 닫기는 `Drop`에서 한 번만 한다.
    unsafe impl Send for Owned {}
    // SAFETY: 위와 같다. 공유해서 하는 일은 조회(`QueryInformationJobObject`)뿐이다.
    unsafe impl Sync for Owned {}
    impl Drop for Owned {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: 이 구조체가 받은 핸들을 한 번만 닫는다.
                unsafe { CloseHandle(self.0) };
            }
        }
    }

    /// 이 스레드의 STA COM 초기화. 버리면 해제한다.
    pub struct Com;
    impl Com {
        pub fn init() -> Result<Com, JobResult> {
            // SAFETY: 예약 인자는 null, 플래그는 문서의 값.
            let hr = unsafe {
                CoInitializeEx(
                    std::ptr::null(),
                    (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
                )
            };
            // S_OK(0)·S_FALSE(1)만 성공이다. 셸 실행은 STA를 권하므로 다른 방식으로 초기화된 스레드면
            // (RPC_E_CHANGED_MODE 등) 실행하지 않는다. 실행 전용 스레드라 보통은 일어나지 않는다.
            if hr == 0 || hr == 1 {
                Ok(Com)
            } else {
                Err(JobResult::NotStarted {
                    reason: NotStartedReason::LaunchFailed,
                    code: Some(hr as u32),
                })
            }
        }
    }
    impl Drop for Com {
        fn drop(&mut self) {
            // SAFETY: 이 스레드에서 성공한 초기화와 짝을 맞춘다.
            unsafe { CoUninitialize() };
        }
    }

    pub enum Ready {
        Process { job: Option<Owned> },
        Shell(Com),
    }

    pub struct Launched {
        /// 셸이 핸들을 주지 않았으면 `None`.
        pub process: Option<Owned>,
        pub job: Option<Owned>,
        /// 작업 개체로 자식까지 추적하려 했는지(현재 사용자 실행).
        pub wanted_job: bool,
    }

    impl Launched {
        pub fn has_job(&self) -> bool {
            self.job.is_some()
        }

        pub fn pid(&self) -> Option<u32> {
            // SAFETY: 열린 프로세스 핸들.
            let process = self.process.as_ref()?;
            Some(unsafe { GetProcessId(process.0) }).filter(|&pid| pid != 0)
        }
    }

    /// 첫 프로세스가 끝날 때까지 기다리고 종료 코드를 돌려준다(못 얻으면 `None`).
    pub fn wait_process(process: &Owned, tick: Duration) -> Result<Option<u32>, ()> {
        loop {
            // SAFETY: 열린 프로세스 핸들, 시간 제한은 밀리초.
            match unsafe { WaitForSingleObject(process.0, tick.as_millis() as u32) } {
                WAIT_OBJECT_0 => break,
                WAIT_TIMEOUT => continue,
                _ => return Err(()),
            }
        }
        let mut code = 0u32;
        // SAFETY: 끝난 프로세스의 핸들, 출력은 지역 변수.
        let ok = unsafe { GetExitCodeProcess(process.0, &mut code) };
        Ok((ok != 0).then_some(code))
    }

    /// 작업 개체 안에서 아직 돌고 있는 프로세스 수. 조회 실패는 `None`.
    pub fn active_processes(job: &Owned) -> Option<u32> {
        let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        // SAFETY: 열린 작업 개체 핸들, 구조체와 그 크기를 함께 넘긴다.
        let ok = unsafe {
            QueryInformationJobObject(
                job.0,
                JobObjectBasicAccountingInformation,
                (&raw mut info).cast(),
                size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                std::ptr::null_mut(),
            )
        };
        (ok != 0).then_some(info.ActiveProcesses)
    }

    fn not_started(code: u32) -> JobResult {
        let reason = if code == ERROR_ELEVATION_REQUIRED {
            NotStartedReason::ElevationRequired
        } else {
            NotStartedReason::LaunchFailed
        };
        JobResult::NotStarted {
            reason,
            code: Some(code),
        }
    }

    /// 기다리기 위한 작업 개체. 제한은 "빠져나가기 허용" 하나뿐이다: 제거 프로그램이 일부 프로세스를 작업 개체
    /// 밖으로 띄우려 할 때(`CREATE_BREAKAWAY_FROM_JOB`) 막혀서 제거가 깨지지 않게 한다. 빠져나간 프로세스는 기다리지
    /// 못한다(설계 9장 남는 위험). 닫을 때 모두 끝내기는 걸지 않는다.
    pub fn new_job() -> Option<Owned> {
        // SAFETY: 보안 속성·이름 없음.
        let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if job.is_null() {
            return None;
        }
        let job = Owned(job);
        // 이 제한은 확장 구조체로만 설정할 수 있다(기본 구조체로 넘기면 ERROR_INVALID_PARAMETER).
        // SAFETY: 0으로 채운 구조체는 "제한 없음"이다.
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_BREAKAWAY_OK;
        // SAFETY: 열린 작업 개체 핸들, 구조체와 그 크기를 함께 넘긴다.
        let ok = unsafe {
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        (ok != 0).then_some(job)
    }

    pub fn create_process(plan: &Plan, job: Option<Owned>) -> Result<Launched, JobResult> {
        let exe = wide(plan.exe.as_os_str());
        // 명령줄의 첫 토큰은 따옴표로 감싼 실행 파일 경로다(경로에는 `"`가 없다: 경로 검사가 거절한다).
        // 경로는 UTF-16 그대로 옮긴다(문자열로 바꾸며 글자를 잃지 않게).
        let quote = u16::from(b'"');
        let mut line = vec![quote];
        line.extend(plan.exe.as_os_str().encode_wide());
        line.push(quote);
        if !plan.args.is_empty() {
            line.push(u16::from(b' '));
            line.extend(plan.args.encode_utf16());
        }
        line.push(0);
        let dir = plan.exe.parent().map(|d| wide(d.as_os_str()));
        let startup = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            ..Default::default()
        };
        let mut info = PROCESS_INFORMATION::default();
        // SAFETY: 0으로 끝나는 실행 파일 경로와 고쳐 쓸 수 있는 명령줄 버퍼, 작업 폴더(실행 파일의 폴더).
        // 핸들은 물려주지 않고, 환경은 비움의 것을 그대로 쓴다. 일시 정지로 만들어 작업 개체에 넣은 뒤 재개한다.
        let ok = unsafe {
            CreateProcessW(
                exe.as_ptr(),
                line.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                CREATE_SUSPENDED,
                std::ptr::null(),
                dir.as_ref().map_or(std::ptr::null(), |d| d.as_ptr()),
                &startup,
                &mut info,
            )
        };
        if ok == 0 {
            // SAFETY: 바로 앞 호출의 오류 코드.
            return Err(not_started(unsafe { GetLastError() }));
        }
        let process = Owned(info.hProcess);
        let thread = Owned(info.hThread);
        // 작업 개체에 넣지 못하면(만들기 실패 등) 첫 프로세스만 기다린다. 기록의 `tracksChildren`이 false가 된다.
        let job = job.filter(|job| {
            // SAFETY: 열린 작업 개체와 프로세스 핸들.
            unsafe { AssignProcessToJobObject(job.0, process.0) != 0 }
        });
        // SAFETY: 일시 정지로 만든 첫 스레드의 핸들. 실패하면 u32::MAX.
        if unsafe { ResumeThread(thread.0) } == u32::MAX {
            // SAFETY: 바로 앞 호출의 오류 코드.
            let code = unsafe { GetLastError() };
            // 방금 일시 정지로 만들어 한 줄도 실행되지 않은 우리 프로세스만 끝낸다. 남겨 두면 영영 멈춘 채로 남는다.
            // SAFETY: 이 함수가 만든 프로세스의 핸들.
            unsafe { TerminateProcess(process.0, 1) };
            return Err(JobResult::NotStarted {
                reason: NotStartedReason::LaunchFailed,
                code: Some(code),
            });
        }
        drop(thread);
        Ok(Launched {
            process: Some(process),
            job,
            wanted_job: true,
        })
    }

    /// 셸 실행. 부르는 쪽이 이 스레드에 STA COM을 초기화해 두었다(`Com`).
    pub fn shell_execute(plan: &Plan) -> Result<Launched, JobResult> {
        let verb = wide(OsStr::new("open"));
        let file = wide(plan.exe.as_os_str());
        let args = wide(OsStr::new(&plan.args));
        let dir = plan.exe.parent().map(|d| wide(d.as_os_str()));
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            // 프로세스 핸들을 받고, 호출이 끝날 때까지 실행을 마치고, 셸이 오류 창을 띄우지 않게 한다
            // (UAC 확인 창은 오류 창이 아니라 그대로 뜬다).
            fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            lpVerb: verb.as_ptr(),
            lpFile: file.as_ptr(),
            lpParameters: if plan.args.is_empty() {
                std::ptr::null()
            } else {
                args.as_ptr()
            },
            lpDirectory: dir.as_ref().map_or(std::ptr::null(), |d| d.as_ptr()),
            nShow: SW_SHOWNORMAL,
            ..Default::default()
        };
        // SAFETY: 구조체 크기를 채웠고, 문자열들은 0으로 끝나며 호출이 끝날 때까지 살아 있다.
        if unsafe { ShellExecuteExW(&mut info) } == 0 {
            // SAFETY: 바로 앞 호출의 오류 코드.
            let code = unsafe { GetLastError() };
            return Err(if code == ERROR_CANCELLED {
                JobResult::ElevationDeclined
            } else {
                not_started(code)
            });
        }
        Ok(Launched {
            process: (!info.hProcess.is_null()).then(|| Owned(info.hProcess)),
            job: None,
            wanted_job: false,
        })
    }
}
