//! 실행 계획(v0.7 설계 2.3, 2.4). 등록 하나에서 "무엇을 어떤 방식으로 실행할지"를 정한다. 실행은 하지 않는다.
//!
//! 운영체제에 묻는 일(파일 확인, Windows Installer 조회, 시스템 폴더)은 `Probe` 트레이트 뒤에 둔다.
//! 앱은 `SystemProbe`를, 테스트는 가짜를 넘겨 판정 규칙을 레지스트리·파일 없이 시험한다.

use super::command::{self, Fallback};
use super::outcome::NotStartedReason;
use super::{RawEntry, RawValues, View};
use crate::delete::fileinfo::FileId;
use serde::Serialize;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// 실행 파일을 열어 확인한 값(설계 2.2-4). 호출 직전에 다시 열어 같은지 비교한다(③).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExeFacts {
    pub id: FileId,
    pub size: u64,
    pub last_write: i64,
    pub change_time: i64,
}

/// Windows Installer 설치 방식(`MSIINSTALLCONTEXT_*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum MsiContext {
    Machine,
    UserManaged,
    UserUnmanaged,
}

/// 실행 방식(설계 U6). HKCU 등록은 현재 권한으로만, HKLM 등록은 셸에 맡겨 필요하면 그 프로그램만 UAC를 띄운다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Launch {
    /// `CreateProcessW`, 현재 권한. 관리자가 필요하다고 거절되면 실행하지 않는다.
    CurrentUser,
    /// `ShellExecuteExW`(동사 `open`). `runas`로 강제로 올리지 않는다.
    Shell,
}

/// MSI 제거 계획.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MsiPlan {
    /// 대문자 `{GUID}`.
    pub product_code: String,
    pub context: MsiContext,
}

/// 실행 계획. 서비스가 보관하고 화면에는 `PlanView`만 보낸다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub view: View,
    pub key_name: OsString,
    /// HKCU 등록이면 지금 사용자의 SID(기록용).
    pub sid: Option<OsString>,
    /// 계획을 만들 때 읽은 등록 값. 실행 직전에 다시 읽어 전부 같은지 비교한다.
    pub values: RawValues,
    pub launch: Launch,
    pub exe: PathBuf,
    pub exe_facts: ExeFacts,
    /// 실행 파일에 넘길 인수. MSI는 앱이 만든 `/x {코드} /norestart`.
    pub args: String,
    pub msi: Option<MsiPlan>,
}

/// 운영체제에 묻는 일.
pub trait Probe {
    /// 실행 파일을 링크를 따라가지 않고 열어 확인한다(일반 파일, 실제 경로가 같음, 로컬 고정 드라이브).
    fn exe_file(&self, path: &Path) -> Result<ExeFacts, Fallback>;
    /// 그 제품 코드가 "설치됨"으로 답하는 설치 방식들. 조회 자체가 실패하면 `Err`.
    fn msi_contexts(&self, product_code: &str) -> Result<Vec<MsiContext>, ()>;
    /// `GetSystemDirectoryW()`(64비트 앱이라 실제 System32).
    fn system_dir(&self) -> Option<PathBuf>;
    /// 지금 사용자의 SID 문자열.
    fn current_sid(&self) -> Option<OsString>;
}

/// 등록 하나로 실행 계획을 만든다(설계 2.2, 2.4). 막는 항목(U10)은 부르는 쪽이 먼저 걸렀다고 본다.
pub fn build(entry: &RawEntry, probe: &dyn Probe) -> Result<Plan, Fallback> {
    let values = &entry.values;
    let command = values.uninstall_string.as_deref();
    let launch = match entry.view {
        View::Hkcu => Launch::CurrentUser,
        View::Hklm64 | View::Hklm32 => Launch::Shell,
    };
    let (exe, args, msi) =
        match command::msi_code(&entry.key_name, values.windows_installer, command) {
            Some(code) => {
                let code = code?;
                let context = msi_context(entry.view, probe.msi_contexts(&code))?;
                let exe = probe
                    .system_dir()
                    .ok_or(Fallback::MsiexecCheckFailed)?
                    .join("msiexec.exe");
                command::check_exe_path(&exe).map_err(|_| Fallback::MsiexecCheckFailed)?;
                let args = format!("/x {code} /norestart");
                let msi = MsiPlan {
                    product_code: code,
                    context,
                };
                (exe, args, Some(msi))
            }
            None => {
                let parsed = command::parse_exe(command.unwrap_or(OsStr::new("")))?;
                (parsed.exe, parsed.args, None)
            }
        };
    let exe_facts = probe.exe_file(&exe).map_err(|reason| {
        if msi.is_some() {
            Fallback::MsiexecCheckFailed
        } else {
            reason
        }
    })?;
    Ok(Plan {
        view: entry.view,
        key_name: entry.key_name.clone(),
        sid: (entry.view == View::Hkcu)
            .then(|| probe.current_sid())
            .flatten(),
        values: values.clone(),
        launch,
        exe,
        exe_facts,
        args,
        msi,
    })
}

/// 설계 2.4-3: 정확히 한 방식에서 설치됐다고 답하고, 그 방식이 등록 위치와 맞아야 한다.
/// HKLM 등록은 컴퓨터 전체, HKCU 등록은 사용자별(관리·비관리).
fn msi_context(view: View, answered: Result<Vec<MsiContext>, ()>) -> Result<MsiContext, Fallback> {
    let answered = answered.map_err(|()| Fallback::MsiCheckFailed)?;
    let context = match answered.as_slice() {
        [] => return Err(Fallback::MsiNotInstalled),
        [one] => *one,
        _ => return Err(Fallback::MsiContextMismatch),
    };
    let expected = match view {
        View::Hklm64 | View::Hklm32 => context == MsiContext::Machine,
        View::Hkcu => matches!(context, MsiContext::UserManaged | MsiContext::UserUnmanaged),
    };
    if expected {
        Ok(context)
    } else {
        Err(Fallback::MsiContextMismatch)
    }
}

/// 확인 창에 보일 계획(설계 2.3). 명령은 보여 주기만 하고, 실행할 때 화면은 `token`만 돌려보낸다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanView {
    pub token: String,
    pub name: String,
    /// 등록된 게시자(서명으로 확인한 값이 아니다).
    pub publisher: Option<String>,
    pub version: Option<String>,
    pub view: View,
    pub install_location: Option<String>,
    pub exe: String,
    pub args: String,
    /// MSI면 제품 코드.
    pub product_code: Option<String>,
    /// 관리자 권한 확인 창(UAC)이 뜰 수 있는지. HKLM 등록만 그렇다.
    pub may_elevate: bool,
}

impl PlanView {
    pub fn new(token: String, plan: &Plan) -> Self {
        let text = |value: &Option<OsString>| {
            value
                .as_deref()
                .map(|v| v.to_string_lossy().trim().to_string())
                .filter(|v| !v.is_empty())
        };
        PlanView {
            token,
            name: text(&plan.values.display_name).unwrap_or_default(),
            publisher: text(&plan.values.publisher),
            version: text(&plan.values.display_version),
            view: plan.view,
            install_location: plan
                .values
                .install_location
                .as_deref()
                .and_then(super::install_location)
                .map(|p| p.to_string_lossy().into_owned()),
            exe: plan.exe.to_string_lossy().into_owned(),
            args: plan.args.clone(),
            product_code: plan.msi.as_ref().map(|m| m.product_code.clone()),
            may_elevate: plan.launch == Launch::Shell,
        }
    }
}

/// 연 실행 파일의 정보를 확인한다: 폴더·재분석 지점이 아니고, 실제로 열린 경로가 명령의 경로와 같고, 이 PC의
/// 고정 드라이브(NTFS)에 있다.
fn exe_facts(
    path: &Path,
    facts: &crate::delete::fileinfo::FileFacts,
    real: crate::delete::policy::RealDir,
) -> Result<ExeFacts, Fallback> {
    use crate::delete::policy::RealDir;
    // FILE_ATTRIBUTE_REPARSE_POINT
    const REPARSE_POINT: u32 = 0x400;
    if facts.directory || facts.reparse_tag != 0 || facts.attributes & REPARSE_POINT != 0 {
        return Err(Fallback::NotPlainFile);
    }
    match real {
        RealDir::Found(real) => {
            if crate::delete::path::same_path(&real, path) != Some(true) {
                return Err(Fallback::PathMismatch);
            }
        }
        RealDir::NotDrive => return Err(Fallback::PathMismatch),
        RealDir::Missing => return Err(Fallback::FileMissing),
        RealDir::Failed => return Err(Fallback::FileCheckFailed),
    }
    crate::delete::volume::check(path).map_err(|_| Fallback::NotLocalDrive)?;
    Ok(ExeFacts {
        id: facts.id,
        size: facts.size,
        last_write: facts.last_write,
        change_time: facts.change_time,
    })
}

/// 호출 직전 확인(설계 2.3-3). 실행 파일을 **읽기 공유만 허락해 열어 쥔 채** 계획 때와 같은지 본다. 이 핸들을 쥔
/// 동안 다른 프로그램은 그 파일을 쓰거나 지우거나 이름을 바꿀 수 없고, 담긴 폴더의 이름도 바꿀 수 없다(이 PC에서
/// 확인). 실행은 그대로 된다. 그래서 확인과 실행 사이에 파일을 바꿔치는 구간이 닫힌다. 실행한 뒤 놓는다.
pub fn hold_exe(path: &Path, expected: &ExeFacts) -> Result<std::fs::File, NotStartedReason> {
    use crate::delete::fileinfo;
    let file = fileinfo::open_keep(path).map_err(|_| NotStartedReason::ExeCheckFailed)?;
    let (facts, real) =
        fileinfo::inspect_handle(&file).map_err(|_| NotStartedReason::ExeCheckFailed)?;
    match exe_facts(path, &facts, real) {
        Ok(facts) if facts == *expected => Ok(file),
        _ => Err(NotStartedReason::ExeChanged),
    }
}

/// 실제 운영체제에 묻는 `Probe`.
pub struct SystemProbe;

impl Probe for SystemProbe {
    fn exe_file(&self, path: &Path) -> Result<ExeFacts, Fallback> {
        use crate::delete::fileinfo::{self, OpenError};
        let (facts, real) = fileinfo::inspect(path).map_err(|err| match err {
            OpenError::Missing => Fallback::FileMissing,
            OpenError::Failed(_) => Fallback::FileCheckFailed,
        })?;
        exe_facts(path, &facts, real)
    }

    fn msi_contexts(&self, product_code: &str) -> Result<Vec<MsiContext>, ()> {
        imp::msi_contexts(product_code)
    }

    fn system_dir(&self) -> Option<PathBuf> {
        imp::system_dir()
    }

    fn current_sid(&self) -> Option<OsString> {
        crate::delete::sync::current_sid()
    }
}

/// 비움이 관리자 권한으로 실행 중인지(설계 U6: 그러면 제거 실행을 모두 끈다). 확인하지 못하면 `true`로 본다.
pub fn is_elevated() -> bool {
    imp::is_elevated().unwrap_or(true)
}

#[cfg(windows)]
mod imp {
    use super::MsiContext;
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_MORE_DATA, ERROR_SUCCESS, ERROR_UNKNOWN_PRODUCT, HANDLE,
    };
    use windows_sys::Win32::Security::{
        GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
    };
    use windows_sys::Win32::System::ApplicationInstallationAndServicing::{
        INSTALLPROPERTY_PRODUCTSTATE, MSIINSTALLCONTEXT, MSIINSTALLCONTEXT_MACHINE,
        MSIINSTALLCONTEXT_USERMANAGED, MSIINSTALLCONTEXT_USERUNMANAGED, MsiGetProductInfoExW,
    };
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    /// 세 설치 방식마다 제품 상태(`State`)를 묻는다. "5"(`INSTALLSTATE_DEFAULT`, 설치됨)만 설치로 센다
    /// ("1"은 광고만 된 상태). 그 방식에 없으면 `ERROR_UNKNOWN_PRODUCT`. 사용자별 방식은 SID를 null로 넘겨
    /// 지금 사용자를 묻는다(컴퓨터 전체 방식은 null이어야 한다).
    pub fn msi_contexts(product_code: &str) -> Result<Vec<MsiContext>, ()> {
        let code: Vec<u16> = product_code.encode_utf16().chain(Some(0)).collect();
        let contexts: [(MSIINSTALLCONTEXT, MsiContext); 3] = [
            (MSIINSTALLCONTEXT_MACHINE, MsiContext::Machine),
            (MSIINSTALLCONTEXT_USERMANAGED, MsiContext::UserManaged),
            (MSIINSTALLCONTEXT_USERUNMANAGED, MsiContext::UserUnmanaged),
        ];
        let mut installed = Vec::new();
        for (raw, context) in contexts {
            let mut buf = [0u16; 16];
            let mut len = buf.len() as u32;
            // SAFETY: 0으로 끝나는 제품 코드와 속성 이름, SID는 null, 버퍼와 그 길이(문자 수)를 함께 넘긴다.
            let status = unsafe {
                MsiGetProductInfoExW(
                    code.as_ptr(),
                    std::ptr::null(),
                    raw,
                    INSTALLPROPERTY_PRODUCTSTATE,
                    buf.as_mut_ptr(),
                    &mut len,
                )
            };
            match status {
                ERROR_SUCCESS => {
                    let value = &buf[..(len as usize).min(buf.len())];
                    if value == [u16::from(b'5')] {
                        installed.push(context);
                    }
                }
                ERROR_UNKNOWN_PRODUCT => {}
                // 상태 값은 한두 글자다. 더 길면 알 수 없는 답이다.
                ERROR_MORE_DATA => return Err(()),
                _ => return Err(()),
            }
        }
        Ok(installed)
    }

    pub fn system_dir() -> Option<PathBuf> {
        let mut buf = vec![0u16; 260];
        // SAFETY: 버퍼와 그 길이(문자 수)를 함께 넘긴다. 0은 실패, 길이 이상이면 버퍼가 모자람.
        let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
        if len == 0 || len >= buf.len() {
            return None;
        }
        Some(PathBuf::from(OsString::from_wide(&buf[..len])))
    }

    pub fn is_elevated() -> Option<bool> {
        struct Token(HANDLE);
        impl Drop for Token {
            fn drop(&mut self) {
                // SAFETY: `OpenProcessToken`이 준 핸들을 한 번만 닫는다.
                unsafe { CloseHandle(self.0) };
            }
        }
        let mut handle: HANDLE = std::ptr::null_mut();
        // SAFETY: 현재 프로세스의 의사 핸들, 출력은 지역 변수.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut handle) } == 0 {
            return None;
        }
        let token = Token(handle);
        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut needed = 0u32;
        // SAFETY: 구조체와 그 크기를 함께 넘긴다.
        let ok = unsafe {
            GetTokenInformation(
                token.0,
                TokenElevation,
                (&raw mut elevation).cast(),
                size_of::<TOKEN_ELEVATION>() as u32,
                &mut needed,
            )
        };
        (ok != 0).then_some(elevation.TokenIsElevated != 0)
    }
}

#[cfg(not(windows))]
mod imp {
    use super::MsiContext;
    use std::path::PathBuf;

    pub fn msi_contexts(_product_code: &str) -> Result<Vec<MsiContext>, ()> {
        Err(())
    }

    pub fn system_dir() -> Option<PathBuf> {
        None
    }

    pub fn is_elevated() -> Option<bool> {
        None
    }
}
