//! Windows가 알려 주는 폴더 위치와 휴지통 정보(v0.3 정리 추천). 읽기 전용이다.
//!
//! 경로는 환경 변수나 화면에서 받지 않고 OS API로 구한다. 환경 변수(`%ProgramFiles%` 등)는
//! 프로세스마다 바뀔 수 있어서다. 임시 폴더만은 Windows도 `TMP`/`TEMP` 환경 변수로 정하므로
//! 그 API(`GetTempPathW`)의 결과를 쓰되, 결과를 따로 검사한다(`locations` 모듈).

use std::path::{Component, Path, PathBuf};

/// 주의 표시(F-REC-4)에 쓰는 시스템 폴더들. 찾지 못한 폴더는 비어 있다.
#[derive(Debug, Clone, Default)]
pub struct SystemDirs {
    pub windows: Option<PathBuf>,
    /// Program Files와 Program Files (x86). 64비트 Windows에서는 둘 다 있다.
    pub program_files: Vec<PathBuf>,
    pub program_data: Option<PathBuf>,
}

impl SystemDirs {
    /// 지금 Windows의 시스템 폴더 위치를 읽는다.
    pub fn current() -> Self {
        let Some(_com) = ComGuard::init(Apartment::Multi) else {
            return Self::default();
        };
        let mut program_files: Vec<PathBuf> = [known::PROGRAM_FILES, known::PROGRAM_FILES_X86]
            .into_iter()
            .filter_map(known_folder)
            .collect();
        program_files.dedup_by(|a, b| same_path(a, b));
        Self {
            windows: known_folder(known::WINDOWS),
            program_files,
            program_data: known_folder(known::PROGRAM_DATA),
        }
    }
}

/// 현재 사용자의 다운로드 폴더. 폴더를 새로 만들지 않고 존재 확인도 하지 않는다(확인은 부르는 쪽이 한다).
pub fn downloads_dir() -> Option<PathBuf> {
    let _com = ComGuard::init(Apartment::Multi)?;
    known_folder(known::DOWNLOADS)
}

/// 현재 사용자의 프로필 폴더(예: `C:\Users\me`). 임시 폴더 경로가 지나치게 넓은지 볼 때 쓴다.
pub fn profile_dir() -> Option<PathBuf> {
    let _com = ComGuard::init(Apartment::Multi)?;
    known_folder(known::PROFILE)
}

/// Known Folder 하나의 위치(삭제 보호 경로용, `delete::policy`). 폴더가 없어도 위치를 돌려준다.
#[cfg(windows)]
pub(crate) fn known_folder_path(id: &windows_sys::core::GUID) -> Option<PathBuf> {
    let _com = ComGuard::init(Apartment::Multi)?;
    imp::known_folder(id)
}

/// 현재 사용자의 임시 폴더(`GetTempPathW`). 끝의 `\`는 떼어 낸다.
pub fn temp_dir() -> Option<PathBuf> {
    imp::temp_dir()
}

/// 모든 드라이브의 휴지통 크기(바이트)와 항목 수. 실패하면 HRESULT 값.
/// 실패를 "비어 있음"으로 바꾸지 않는다(빈 휴지통과 구분해야 한다).
pub fn recycle_bin() -> Result<(u64, u64), i32> {
    imp::recycle_bin()
}

/// 폴더를 탐색기로 연다. 부르는 쪽이 먼저 읽을 수 있는 일반 폴더인지 확인한다(`locations::check_readable_dir`).
///
/// `explorer.exe`에 경로를 명령줄 인자로 넘기지 않는다. 탐색기는 쉼표를 구분자로 읽는 자체 문법이 있어
/// 이름에 쉼표가 든 폴더가 다른 뜻이 될 수 있다(GPT 지적). 셸 API에 "explore" 동작으로 넘기면
/// 폴더에만 적용되는 동작이라, 확인 뒤 그 자리가 파일로 바뀌었어도 파일을 실행하지 않고 실패한다.
pub fn explore_folder(path: &Path) -> Result<(), ()> {
    let _com = ComGuard::init(Apartment::Single).ok_or(())?;
    imp::shell_execute("explore", path.as_os_str())
}

/// 휴지통 창을 연다. 경로가 아니라 고정된 셸 위치(`shell:RecycleBinFolder`)다.
pub fn open_recycle_bin() -> Result<(), ()> {
    let _com = ComGuard::init(Apartment::Single).ok_or(())?;
    imp::shell_execute("open", std::ffi::OsStr::new("shell:RecycleBinFolder"))
}

/// Windows 설정의 "설치된 앱" 화면을 연다(v0.7 설계 U5). 고정된 주소(`ms-settings:appsfeatures`)이고 인수가 없다.
pub fn open_installed_apps() -> Result<(), ()> {
    let _com = ComGuard::init(Apartment::Single).ok_or(())?;
    imp::shell_execute("open", std::ffi::OsStr::new("ms-settings:appsfeatures"))
}

/// 네트워크 경로(UNC, 네트워크 드라이브)인지. 정리 추천은 이 PC의 디스크만 다룬다.
pub fn is_remote(path: &Path) -> bool {
    imp::is_remote(path)
}

/// 대소문자를 가리지 않고 경로 구성 요소 단위로 `path`가 `base` 아래(또는 같음)인지.
/// 문자열 접두어로 비교하면 `C:\WindowsBackup`이 `C:\Windows` 아래로 잘못 잡힌다.
pub fn is_within(path: &Path, base: &Path) -> bool {
    let mut path = path.components();
    for b in base.components() {
        match path.next() {
            Some(p) if same_component(p, b) => {}
            _ => return false,
        }
    }
    true
}

pub fn same_path(a: &Path, b: &Path) -> bool {
    is_within(a, b) && is_within(b, a)
}

fn same_component(a: Component, b: Component) -> bool {
    // Windows 파일 이름 비교는 대소문자를 가리지 않는다. 주의 표시와 중복 확인에만 쓰므로
    // 유니코드 소문자 변환으로 충분하다(NTFS의 대문자 표와 아주 드물게 다를 수 있다).
    a.as_os_str().to_string_lossy().to_lowercase() == b.as_os_str().to_string_lossy().to_lowercase()
}

mod known {
    // Known Folder ID. 출처: Microsoft "KNOWNFOLDERID".
    #[cfg(windows)]
    pub use windows_sys::Win32::UI::Shell::{
        FOLDERID_Downloads as DOWNLOADS, FOLDERID_Profile as PROFILE,
        FOLDERID_ProgramData as PROGRAM_DATA, FOLDERID_ProgramFiles as PROGRAM_FILES,
        FOLDERID_ProgramFilesX86 as PROGRAM_FILES_X86, FOLDERID_Windows as WINDOWS,
    };

    #[cfg(not(windows))]
    pub type Id = ();
    #[cfg(not(windows))]
    pub const DOWNLOADS: Id = ();
    #[cfg(not(windows))]
    pub const PROGRAM_DATA: Id = ();
    #[cfg(not(windows))]
    pub const PROGRAM_FILES: Id = ();
    #[cfg(not(windows))]
    pub const PROGRAM_FILES_X86: Id = ();
    #[cfg(not(windows))]
    pub const PROFILE: Id = ();
    #[cfg(not(windows))]
    pub const WINDOWS: Id = ();
}

#[cfg(windows)]
fn known_folder(id: windows_sys::core::GUID) -> Option<PathBuf> {
    imp::known_folder(&id)
}

#[cfg(not(windows))]
fn known_folder(_id: known::Id) -> Option<PathBuf> {
    None
}

/// COM 스레드 방식. Known Folder 조회는 어느 쪽이든 되고, 셸 실행(ShellExecute)은 문서가 STA를 권한다.
#[derive(Clone, Copy)]
enum Apartment {
    Multi,
    Single,
}

/// 이 스레드에서 COM을 쓸 수 있게 한다. Known Folder API와 셸 실행이 COM 위에서 돈다.
/// 직접 초기화한 경우에만 끝낼 때 해제한다(이미 다른 방식으로 초기화된 스레드는 건드리지 않는다).
/// 초기화가 아예 실패하면(`None`) 부르는 쪽은 COM이 필요한 일을 하지 않는다.
struct ComGuard {
    #[cfg_attr(not(windows), allow(dead_code))]
    initialized: bool,
}

impl ComGuard {
    fn init(apartment: Apartment) -> Option<Self> {
        imp::com_init(apartment).map(|initialized| Self { initialized })
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        #[cfg(windows)]
        if self.initialized {
            imp::com_uninit();
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::Apartment;
    use std::ffi::OsStr;
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::ffi::OsStringExt;
    use std::path::{Path, PathBuf};
    use windows_sys::Win32::Foundation::RPC_E_CHANGED_MODE;
    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetTempPathW};
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, COINIT_MULTITHREADED, CoInitializeEx,
        CoTaskMemFree, CoUninitialize,
    };
    use windows_sys::Win32::System::WindowsProgramming::DRIVE_REMOTE;
    use windows_sys::Win32::UI::Shell::{
        KF_FLAG_DONT_VERIFY, SHGetKnownFolderPath, SHQUERYRBINFO, SHQueryRecycleBinW, ShellExecuteW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows_sys::core::{GUID, PWSTR};

    /// `Some(true)`: 이 호출이 초기화했으니 나중에 해제한다. `Some(false)`: 이미 다른 방식으로
    /// 초기화된 스레드(RPC_E_CHANGED_MODE)라 COM은 쓸 수 있고 해제하지 않는다. `None`: 쓸 수 없다.
    pub fn com_init(apartment: Apartment) -> Option<bool> {
        let flags = match apartment {
            Apartment::Multi => COINIT_MULTITHREADED,
            Apartment::Single => COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE,
        };
        // SAFETY: 예약 인자는 null이어야 하고, 플래그는 문서의 값이다.
        let hr = unsafe { CoInitializeEx(std::ptr::null(), flags as u32) };
        match hr {
            // S_OK(0), S_FALSE(1, 같은 방식으로 이미 초기화됨): 둘 다 짝을 맞춰 해제해야 한다.
            0 | 1 => Some(true),
            RPC_E_CHANGED_MODE => Some(false),
            _ => None,
        }
    }

    pub fn shell_execute(verb: &str, target: &OsStr) -> Result<(), ()> {
        let verb: Vec<u16> = verb.encode_utf16().chain(Some(0)).collect();
        let target: Vec<u16> = target.encode_wide().chain(Some(0)).collect();
        // SAFETY: 두 문자열은 0으로 끝나고 호출이 끝날 때까지 살아 있다. 창·인자·작업 폴더는 없음(null).
        let result = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                target.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        // 성공하면 32보다 큰 값을 돌려준다(문서).
        if result as isize > 32 {
            Ok(())
        } else {
            Err(())
        }
    }

    pub fn com_uninit() {
        // SAFETY: `com_init`이 성공한 같은 스레드에서 한 번만 부른다(ComGuard가 보장).
        unsafe { CoUninitialize() }
    }

    pub fn known_folder(id: &GUID) -> Option<PathBuf> {
        let mut raw: PWSTR = std::ptr::null_mut();
        // KF_FLAG_DONT_VERIFY: 폴더가 없을 때 만들거나 확인하지 않는다. 있는지는 부르는 쪽이 본다.
        // SAFETY: `id`는 유효한 GUID, 토큰 null은 현재 사용자, `raw`는 결과 포인터를 받을 변수다.
        let hr = unsafe {
            SHGetKnownFolderPath(
                id,
                KF_FLAG_DONT_VERIFY as u32,
                std::ptr::null_mut(),
                &mut raw,
            )
        };
        // 실패해도 `raw`는 해제해야 한다(문서). null이면 CoTaskMemFree가 아무것도 하지 않는다.
        let path = if hr == 0 && !raw.is_null() {
            // SAFETY: 성공하면 `raw`는 0으로 끝나는 UTF-16 문자열이다.
            let len = (0..).take_while(|&i| unsafe { *raw.add(i) } != 0).count();
            let slice = unsafe { std::slice::from_raw_parts(raw, len) };
            Some(PathBuf::from(OsString::from_wide(slice)))
        } else {
            None
        };
        // SAFETY: SHGetKnownFolderPath가 CoTaskMemAlloc으로 할당한 메모리다.
        unsafe { CoTaskMemFree(raw as *const _) };
        path.filter(|p| p.is_absolute())
    }

    pub fn temp_dir() -> Option<PathBuf> {
        // MAX_PATH + 1이면 충분하다(문서). 더 길면 필요한 길이를 돌려주므로 한 번 더 받는다.
        let mut buf = vec![0u16; 261];
        loop {
            let cap = u32::try_from(buf.len()).ok()?;
            // SAFETY: `buf`는 `cap`개의 u16을 쓸 수 있다.
            let len = unsafe { GetTempPathW(cap, buf.as_mut_ptr()) } as usize;
            if len == 0 {
                return None;
            }
            if len < buf.len() {
                buf.truncate(len);
                break;
            }
            buf.resize(len + 1, 0);
        }
        let path = PathBuf::from(OsString::from_wide(&buf));
        // "C:\Users\me\AppData\Local\Temp\"의 끝 구분자를 뗀다(구성 요소 비교에는 상관없지만 표시용).
        let trimmed = path.components().collect::<PathBuf>();
        Some(trimmed).filter(|p| p.is_absolute())
    }

    pub fn recycle_bin() -> Result<(u64, u64), i32> {
        let mut info = SHQUERYRBINFO {
            cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32,
            ..Default::default()
        };
        // 경로 null: 모든 드라이브의 휴지통을 합친다.
        // SAFETY: `info`는 cbSize를 채운 쓰기 가능한 구조체다.
        let hr = unsafe { SHQueryRecycleBinW(std::ptr::null(), &mut info) };
        if hr != 0 {
            return Err(hr);
        }
        let size = info.i64Size;
        let items = info.i64NumItems;
        Ok((size.max(0) as u64, items.max(0) as u64))
    }

    pub fn is_remote(path: &Path) -> bool {
        use std::path::{Component, Prefix};
        let Some(Component::Prefix(prefix)) = path.components().next() else {
            return false;
        };
        match prefix.kind() {
            Prefix::UNC(..) | Prefix::VerbatimUNC(..) => true,
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
                let root: Vec<u16> = format!("{}:\\", letter as char)
                    .encode_utf16()
                    .chain(Some(0))
                    .collect();
                // SAFETY: `root`는 0으로 끝나는 "X:\" 문자열이다.
                unsafe { GetDriveTypeW(root.as_ptr()) == DRIVE_REMOTE }
            }
            // \\?\Volume{...} 같은 형식은 정리 추천 위치로 쓰지 않는다.
            _ => true,
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use std::path::{Path, PathBuf};

    pub fn com_init(_apartment: super::Apartment) -> Option<bool> {
        None
    }
    pub fn shell_execute(_verb: &str, _target: &std::ffi::OsStr) -> Result<(), ()> {
        Err(())
    }
    pub fn temp_dir() -> Option<PathBuf> {
        None
    }
    pub fn recycle_bin() -> Result<(u64, u64), i32> {
        Err(-1)
    }
    pub fn is_remote(_path: &Path) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn within_compares_whole_components_ignoring_case() {
        let windows = Path::new(r"C:\Windows");
        assert!(is_within(Path::new(r"c:\windows\System32\x.dll"), windows));
        assert!(is_within(Path::new(r"C:\Windows"), windows));
        assert!(!is_within(Path::new(r"C:\WindowsBackup\x"), windows));
        assert!(!is_within(Path::new(r"D:\Windows\x"), windows));
        assert!(same_path(Path::new(r"C:\Temp\"), Path::new(r"c:\temp")));
    }

    #[test]
    fn system_dirs_are_found_on_this_pc() {
        // 위치를 읽기만 한다.
        let dirs = SystemDirs::current();
        let windows = dirs.windows.expect("Windows 폴더");
        assert!(windows.join("System32").is_dir());
        assert!(!dirs.program_files.is_empty());
        assert!(dirs.program_data.is_some());
        assert!(downloads_dir().is_some_and(|p| p.is_absolute()));
        assert!(profile_dir().is_some_and(|p| p.is_dir()));
        assert!(temp_dir().is_some_and(|p| p.is_dir()));
        assert!(!is_remote(&windows));
        assert!(is_remote(Path::new(r"\\server\share\x")));
    }

    #[test]
    fn recycle_bin_query_succeeds() {
        // 크기와 개수를 읽기만 한다(비우지 않는다).
        assert!(recycle_bin().is_ok());
    }
}
