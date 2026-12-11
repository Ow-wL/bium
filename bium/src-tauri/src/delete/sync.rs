//! 동기화 폴더(설계 3.4). "조회 성공 + 동기화 폴더 아님"일 때만 통과한다.
//!
//! 세 가지를 모두 본다.
//! 1. 대상별 `CfGetSyncRootInfoByPath`: 동기화 프로그램이 지금 연결한 폴더인지.
//! 2. 등록된 동기화 루트(레지스트리 `SyncRootManager`의 내 SID 값): 프로그램이 꺼져 있어도 남는다.
//!    (이 PC에서 OneDrive가 꺼져 있을 때 1은 "아님"을 돌려줬지만 2에는 OneDrive 폴더가 있었다.)
//!    설계의 `GetCurrentSyncRoots`(WinRT)는 이 앱이 쓰는 `windows-sys`로 부를 수 없어 이 레지스트리로 대신한다.
//! 3. 환경 변수 `OneDrive`, `OneDriveConsumer`, `OneDriveCommercial`의 폴더.
//!
//! 파일 속성 신호(클라우드 속성)는 `snapshot::file_conditions`가 본다.

use super::BlockReason;
use super::path;
use super::policy::{RealDir, real_dir};
use std::path::{Path, PathBuf};

/// `CfGetSyncRootInfoByPath`의 결과.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CfState {
    /// 동기화 루트 아래가 아니다(`ERROR_CLOUD_FILE_NOT_UNDER_SYNC_ROOT`).
    NotUnder,
    /// 동기화 루트 아래다(조회 성공).
    Under,
    /// 그 밖의 오류, 또는 이 Windows에 함수가 없음(HRESULT, 없으면 0).
    Failed(i32),
}

/// `HRESULT_FROM_WIN32(ERROR_CLOUD_FILE_NOT_UNDER_SYNC_ROOT = 390)`. 이 PC(Windows 11)에서 확인했다.
pub const HR_NOT_UNDER_SYNC_ROOT: i32 = 0x8007_0186_u32 as i32;

pub fn cf_state_from(hr: i32) -> CfState {
    match hr {
        0.. => CfState::Under,
        HR_NOT_UNDER_SYNC_ROOT => CfState::NotUnder,
        _ => CfState::Failed(hr),
    }
}

/// 등록된 동기화 루트와 환경 변수 폴더. 준비·실행마다 한 번 읽는다.
#[derive(Debug, Clone, Default)]
pub struct SyncRoots {
    roots: Vec<PathBuf>,
}

impl SyncRoots {
    /// 이 PC의 값을 읽는다. 레지스트리 조회 실패(권한, 형식 오류)는 `SyncCheckFailed`.
    pub fn load() -> Result<Self, BlockReason> {
        let mut found = imp::registered_roots().ok_or(BlockReason::SyncCheckFailed)?;
        for name in ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"] {
            if let Some(value) = std::env::var_os(name).filter(|v| !v.is_empty()) {
                found.push(PathBuf::from(value));
            }
        }
        Self::from_paths(found)
    }

    /// 경로 목록에서 만든다. 네트워크 경로(`\\server\share`)는 그 아래 파일을 어차피 지우지 않으므로 뺀다.
    /// 그 밖에 해석할 수 없는 경로는 확인 실패다(잘못된 등록값을 "등록 없음"으로 넘기지 않는다).
    /// 폴더가 있으면 실제 경로도 넣는다. 열기에 실패하면(권한 등) 확인 실패다.
    pub fn from_paths(paths: Vec<PathBuf>) -> Result<Self, BlockReason> {
        let mut roots = Vec::new();
        for root in paths {
            let root = path::strip_verbatim(&root).unwrap_or(root);
            if path::parse(&root).is_none() {
                if is_network(&root) {
                    continue;
                }
                return Err(BlockReason::SyncCheckFailed);
            }
            match real_dir(&root) {
                RealDir::Found(real) => roots.push(real),
                RealDir::Missing | RealDir::NotDrive => {}
                RealDir::Failed => return Err(BlockReason::SyncCheckFailed),
            }
            roots.push(root);
        }
        Ok(Self { roots })
    }

    /// 대상 하나를 판정한다. `real`은 대상의 실제 경로, `cf`는 그 경로의 `CfGetSyncRootInfoByPath` 결과.
    pub fn check(&self, real: &Path, cf: CfState) -> Result<(), BlockReason> {
        match cf {
            CfState::Under => return Err(BlockReason::SyncFolder),
            CfState::Failed(_) => return Err(BlockReason::SyncCheckFailed),
            CfState::NotUnder => {}
        }
        for root in &self.roots {
            match path::is_within(real, root) {
                Some(false) => {}
                Some(true) => return Err(BlockReason::SyncFolder),
                None => return Err(BlockReason::SyncCheckFailed),
            }
        }
        Ok(())
    }
}

/// `\\server\share\...` 형태(`\\?\`, `\\.\` 장치 경로는 아님).
fn is_network(path: &Path) -> bool {
    let text = path.as_os_str().to_string_lossy();
    text.starts_with(r"\\") && !text.starts_with(r"\\?\") && !text.starts_with(r"\\.\")
}

/// `RegGetValueW`가 REG_SZ로 돌려준 바이트(`len`바이트)를 경로 문자열로. 끝의 0 하나는 허용하고,
/// 홀수 바이트, 빈 값, 중간의 0은 형식 오류(`None`)다.
pub fn registry_text(buf: &[u16], len: usize) -> Option<std::ffi::OsString> {
    if !len.is_multiple_of(2) || len / 2 > buf.len() {
        return None;
    }
    let units = &buf[..len / 2];
    let units = units.strip_suffix(&[0]).unwrap_or(units);
    if units.is_empty() || units.contains(&0) {
        return None;
    }
    Some(imp::from_wide(units))
}

/// 대상 경로의 `CfGetSyncRootInfoByPath` 결과.
pub fn cf_state(path: &Path) -> CfState {
    imp::cf_state(path)
}

#[cfg(windows)]
mod imp {
    use super::{CfState, cf_state_from};
    use std::ffi::{OsString, c_void};
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};
    use std::sync::OnceLock;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Foundation::{
        ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS, LocalFree,
    };
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
    };
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY, RRF_NOEXPAND, RRF_RT_REG_SZ,
        RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
        s.encode_wide().chain(Some(0)).collect()
    }

    pub fn from_wide(units: &[u16]) -> OsString {
        OsString::from_wide(units)
    }

    type CfGetSyncRootInfoByPath =
        unsafe extern "system" fn(*const u16, i32, *mut c_void, u32, *mut u32) -> i32;

    /// `cldapi.dll`을 시스템 폴더에서만 찾아 동적으로 연다. 이 함수는 Windows 10 1709부터 있으므로,
    /// 정적으로 연결하면 그 이전 Windows 10에서 앱 전체가 시작되지 않는다.
    fn cf_function() -> Option<CfGetSyncRootInfoByPath> {
        static FUNCTION: OnceLock<Option<usize>> = OnceLock::new();
        let address = *FUNCTION.get_or_init(|| {
            let name: Vec<u16> = "cldapi.dll".encode_utf16().chain(Some(0)).collect();
            // SAFETY: 0으로 끝나는 이름, 시스템 폴더에서만 찾는다. 모듈은 프로세스 끝까지 둔다.
            let module = unsafe {
                LoadLibraryExW(
                    name.as_ptr(),
                    std::ptr::null_mut(),
                    LOAD_LIBRARY_SEARCH_SYSTEM32,
                )
            };
            if module.is_null() {
                return None;
            }
            // SAFETY: 모듈은 살아 있고 함수 이름은 0으로 끝나는 ASCII다.
            let proc =
                unsafe { GetProcAddress(module, c"CfGetSyncRootInfoByPath".as_ptr().cast()) };
            proc.map(|f| f as usize)
        });
        // SAFETY: 주소는 위에서 얻은 `CfGetSyncRootInfoByPath`이고, 시그니처는 문서(cfapi.h)와 같다.
        address.map(|a| unsafe { std::mem::transmute::<usize, CfGetSyncRootInfoByPath>(a) })
    }

    pub fn cf_state(path: &Path) -> CfState {
        let Some(function) = cf_function() else {
            return CfState::Failed(0);
        };
        let path = wide(path.as_os_str());
        // 기본 정보(CF_SYNC_ROOT_BASIC_INFO)는 루트 ID 길이만큼 가변이라 넉넉한 버퍼를 준다. 내용은 보지 않는다.
        let mut buf = vec![0u64; 512];
        let mut returned = 0u32;
        // SAFETY: 경로는 0으로 끝나고, 버퍼와 그 바이트 수를 함께 넘긴다. 0 = CF_SYNC_ROOT_INFO_BASIC.
        let hr = unsafe {
            function(
                path.as_ptr(),
                0,
                buf.as_mut_ptr().cast(),
                (buf.len() * 8) as u32,
                &mut returned,
            )
        };
        cf_state_from(hr)
    }

    /// 지금 사용자의 SID 문자열(`S-1-5-21-...`).
    pub fn current_sid() -> Option<OsString> {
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
        // TOKEN_USER 뒤에 SID가 이어 붙는다. 8바이트 정렬 버퍼에 받는다.
        let mut buf = vec![0u64; 64];
        let mut needed = 0u32;
        // SAFETY: 버퍼와 그 바이트 수를 함께 넘긴다.
        let ok = unsafe {
            GetTokenInformation(
                token.0,
                TokenUser,
                buf.as_mut_ptr().cast(),
                (buf.len() * 8) as u32,
                &mut needed,
            )
        };
        if ok == 0 {
            return None;
        }
        // SAFETY: 성공했으므로 버퍼 앞부분은 TOKEN_USER다(버퍼는 8바이트 정렬).
        let sid = unsafe { (*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid };
        let mut text: *mut u16 = std::ptr::null_mut();
        // SAFETY: `sid`는 `buf` 안을 가리키고 `buf`는 아직 살아 있다. 결과 문자열은 아래에서 `LocalFree`로 푼다.
        if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 || text.is_null() {
            return None;
        }
        // SAFETY: `text`는 0으로 끝나는 UTF-16 문자열이다.
        let len = (0..).take_while(|&i| unsafe { *text.add(i) } != 0).count();
        // SAFETY: 위에서 센 길이만큼 읽고, 문자열은 한 번만 푼다.
        let result = OsString::from_wide(unsafe { std::slice::from_raw_parts(text, len) });
        unsafe { LocalFree(text.cast()) };
        Some(result)
    }

    struct Key(HKEY);
    impl Drop for Key {
        fn drop(&mut self) {
            // SAFETY: `RegOpenKeyExW`가 연 키를 한 번만 닫는다.
            unsafe { RegCloseKey(self.0) };
        }
    }

    /// `HKLM\...\SyncRootManager\*\UserSyncRoots`에서 내 SID 값(REG_SZ 경로)을 모은다.
    /// 키 없음 = 등록 없음. 권한·형식 오류나 열거 중 오류는 `None`(확인 실패).
    pub fn registered_roots() -> Option<Vec<PathBuf>> {
        let sid = current_sid()?;
        let base = wide(std::ffi::OsStr::new(
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\SyncRootManager",
        ));
        let Some(manager) = open_key(HKEY_LOCAL_MACHINE, &base)? else {
            return Some(Vec::new());
        };
        let mut roots = Vec::new();
        for index in 0u32.. {
            let mut name = vec![0u16; 512];
            let mut len = name.len() as u32;
            // SAFETY: 이름 버퍼와 그 길이(문자 수)를 함께 넘기고, 나머지 출력은 null이다.
            let status = unsafe {
                RegEnumKeyExW(
                    manager.0,
                    index,
                    name.as_mut_ptr(),
                    &mut len,
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            match status {
                ERROR_SUCCESS => {}
                ERROR_NO_MORE_ITEMS => break,
                _ => return None,
            }
            let mut sub = OsString::from_wide(name.get(..len as usize)?);
            sub.push(r"\UserSyncRoots");
            // 하위 키도 64비트 뷰로 연다. 없으면 이 공급자는 사용자 루트를 등록하지 않은 것이다.
            let Some(user_roots) = open_key(manager.0, &wide(&sub))? else {
                continue;
            };
            if let Some(root) = string_value(&user_roots, &sid)? {
                roots.push(PathBuf::from(root));
            }
        }
        Some(roots)
    }

    /// 키를 64비트 뷰, 읽기 전용으로 연다. 없으면 `Some(None)`, 오류는 `None`.
    fn open_key(parent: HKEY, name: &[u16]) -> Option<Option<Key>> {
        let mut raw: HKEY = std::ptr::null_mut();
        // SAFETY: 0으로 끝나는 키 이름, 출력은 지역 변수.
        let status = unsafe {
            RegOpenKeyExW(
                parent,
                name.as_ptr(),
                0,
                KEY_READ | KEY_WOW64_64KEY,
                &mut raw,
            )
        };
        match status {
            ERROR_SUCCESS => Some(Some(Key(raw))),
            ERROR_FILE_NOT_FOUND => Some(None),
            _ => None,
        }
    }

    /// 열린 키의 REG_SZ 값 하나. 값이 없으면 `Some(None)`, 오류·형식 오류는 `None`.
    /// `RRF_NOEXPAND`: REG_EXPAND_SZ를 펼쳐 REG_SZ처럼 받지 않고 형식 오류로 본다.
    fn string_value(key: &Key, value: &std::ffi::OsStr) -> Option<Option<OsString>> {
        let value = wide(value);
        let mut buf = vec![0u16; 1024];
        for _ in 0..3 {
            let mut size = (buf.len() * 2) as u32;
            // SAFETY: 0으로 끝나는 값 이름, 버퍼와 그 바이트 수를 함께 넘긴다.
            let status = unsafe {
                RegGetValueW(
                    key.0,
                    std::ptr::null(),
                    value.as_ptr(),
                    RRF_RT_REG_SZ | RRF_NOEXPAND,
                    std::ptr::null_mut(),
                    buf.as_mut_ptr().cast(),
                    &mut size,
                )
            };
            match status {
                ERROR_SUCCESS => return super::registry_text(&buf, size as usize).map(Some),
                ERROR_FILE_NOT_FOUND => return Some(None),
                ERROR_MORE_DATA => buf.resize((size as usize).div_ceil(2) + 1, 0),
                _ => return None,
            }
        }
        None
    }
}

#[cfg(not(windows))]
mod imp {
    use super::CfState;
    use std::path::{Path, PathBuf};

    pub fn cf_state(_path: &Path) -> CfState {
        CfState::Failed(0)
    }
    pub fn registered_roots() -> Option<Vec<PathBuf>> {
        None
    }
    pub fn from_wide(units: &[u16]) -> std::ffi::OsString {
        String::from_utf16_lossy(units).into()
    }
}

#[cfg(windows)]
pub fn current_sid() -> Option<std::ffi::OsString> {
    imp::current_sid()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roots(paths: &[&str]) -> SyncRoots {
        SyncRoots {
            roots: paths.iter().map(PathBuf::from).collect(),
        }
    }

    #[test]
    fn cf_codes_map_to_states() {
        assert_eq!(cf_state_from(0), CfState::Under);
        assert_eq!(cf_state_from(HR_NOT_UNDER_SYNC_ROOT), CfState::NotUnder);
        // 파일 없음, 권한 없음 등은 확인 실패.
        assert_eq!(
            cf_state_from(0x8007_0002_u32 as i32),
            CfState::Failed(0x8007_0002_u32 as i32)
        );
        // 클라우드 파일 필터가 그 볼륨에 붙어 있지 않을 때 나오는 코드(GitHub VM에서 관측). 문서가 "루트 밖"을
        // 보장하지 않으므로 막는다(GPT 검토, 2026-12-12).
        assert_eq!(
            cf_state_from(0x8007_0001_u32 as i32),
            CfState::Failed(0x8007_0001_u32 as i32)
        );
        assert_eq!(
            cf_state_from(0x8007_0005_u32 as i32),
            CfState::Failed(0x8007_0005_u32 as i32)
        );
    }

    #[test]
    fn registered_roots_and_cf_result_both_block() {
        let sync = roots(&[r"C:\Users\me\OneDrive", r"D:\Dropbox"]);
        let file = Path::new(r"C:\Users\me\Data\a.txt");
        assert_eq!(sync.check(file, CfState::NotUnder), Ok(()));
        assert_eq!(
            sync.check(file, CfState::Under),
            Err(BlockReason::SyncFolder)
        );
        assert_eq!(
            sync.check(file, CfState::Failed(5)),
            Err(BlockReason::SyncCheckFailed)
        );
        for inside in [r"c:\users\ME\onedrive\Docs\a.txt", r"D:\Dropbox\x.zip"] {
            assert_eq!(
                sync.check(Path::new(inside), CfState::NotUnder),
                Err(BlockReason::SyncFolder),
                "{inside}"
            );
        }
        assert_eq!(
            sync.check(
                Path::new(r"C:\Users\me\OneDriveBackup\a"),
                CfState::NotUnder
            ),
            Ok(())
        );
    }

    #[test]
    fn non_drive_roots_are_ignored() {
        let sync = SyncRoots::from_paths(vec![
            PathBuf::from(r"\\server\share\sync"),
            PathBuf::from(r"C:\Nowhere\bium-sync-test-missing"),
        ])
        .unwrap();
        assert_eq!(
            sync.roots,
            [PathBuf::from(r"C:\Nowhere\bium-sync-test-missing")]
        );
        // 네트워크 경로가 아닌데 해석할 수 없는 등록값은 "등록 없음"이 아니라 확인 실패다.
        for bad in [r"relative\sync", r"C:\a\..\b", r"\\?\Volume{x}\sync", ""] {
            assert_eq!(
                SyncRoots::from_paths(vec![PathBuf::from(bad)]).map(|_| ()),
                Err(BlockReason::SyncCheckFailed),
                "{bad}"
            );
        }
    }

    #[test]
    fn registry_strings_are_validated() {
        let text = |s: &str, extra: &[u16]| {
            let mut units: Vec<u16> = s.encode_utf16().collect();
            units.extend_from_slice(extra);
            let len = units.len() * 2;
            (units, len)
        };
        let (buf, len) = text(r"C:\Users\me\OneDrive", &[0]);
        assert_eq!(
            registry_text(&buf, len),
            Some(r"C:\Users\me\OneDrive".into())
        );
        let (buf, len) = text(r"C:\a", &[]);
        assert_eq!(registry_text(&buf, len), Some(r"C:\a".into()));
        // 빈 값, 0만 있는 값, 중간의 0, 홀수 바이트, 버퍼보다 긴 길이.
        assert_eq!(registry_text(&[0], 2), None);
        assert_eq!(registry_text(&[], 0), None);
        let (buf, len) = text("C:\\a", &[0, 0x62, 0]);
        assert_eq!(registry_text(&buf, len), None);
        let (buf, len) = text(r"C:\a", &[0]);
        assert_eq!(registry_text(&buf, len - 1), None);
        assert_eq!(registry_text(&buf, len + 2), None);
    }

    /// 이 PC의 값을 읽기만 한다.
    #[cfg(windows)]
    #[test]
    fn this_pc_sync_state_is_readable() {
        let sid = current_sid().expect("SID");
        assert!(sid.to_string_lossy().starts_with("S-1-"));
        let sync = SyncRoots::load().expect("동기화 루트");
        let temp = tempfile::tempdir().unwrap();
        let file = crate::delete::policy::real_path(temp.path())
            .unwrap()
            .join("bium-sync-test.txt");
        std::fs::write(&file, b"x").unwrap();
        // 임시 폴더는 동기화 폴더가 아니다(이 PC에서 확인한 오류 코드가 그대로인지).
        assert_eq!(cf_state(&file), CfState::NotUnder);
        assert_eq!(sync.check(&file, cf_state(&file)), Ok(()));
        // 등록된 루트가 있으면 그 아래는 막힌다.
        if let Some(root) = sync.roots.first() {
            assert_eq!(
                sync.check(&root.join("a.txt"), CfState::NotUnder),
                Err(BlockReason::SyncFolder)
            );
        }
    }
}
