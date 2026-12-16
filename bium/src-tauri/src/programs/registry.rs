//! `Uninstall` 키 읽기(설계 2.1). 읽기 전용(`KEY_READ`)으로만 연다. 이 모듈에는 레지스트리에 쓰는 코드가 없다.
//!
//! 읽을 곳(`Source`)은 주입한다. 앱은 `production_sources()`의 3곳을, 테스트는
//! `HKCU\Software\BiumTest\<난수>\...` 아래의 테스트 전용 키를 넘긴다.

use super::{RawEntry, RawValues, View};
use std::ffi::OsStr;

/// 레지스트리 루트.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Root {
    LocalMachine,
    CurrentUser,
}

/// 읽을 `Uninstall` 키 하나. `view`가 어느 등록 뷰로 열지(64·32비트)와 화면 표시를 정한다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub view: View,
    pub root: Root,
    pub path: String,
}

const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";

/// 앱이 읽는 3곳(설계 2.1). HKCU의 `WOW6432Node`는 읽지 않는다(32비트 앱의 HKCU 등록은 리디렉션되지 않는다).
pub fn production_sources() -> Vec<Source> {
    vec![
        Source {
            view: View::Hklm64,
            root: Root::LocalMachine,
            path: UNINSTALL.into(),
        },
        Source {
            view: View::Hklm32,
            root: Root::LocalMachine,
            path: UNINSTALL.into(),
        },
        Source {
            view: View::Hkcu,
            root: Root::CurrentUser,
            path: UNINSTALL.into(),
        },
    ]
}

/// 읽은 결과. `skipped`는 열지 못한 하위 키 수, `unreadable`은 열지 못한 `Uninstall` 키의 뷰.
/// `Uninstall` 키 자체가 없으면(HKCU에 흔함) 오류가 아니라 빈 목록이다.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ReadResult {
    pub entries: Vec<RawEntry>,
    pub skipped: u32,
    pub unreadable: Vec<View>,
}

/// 주어진 곳들을 읽는다.
pub fn read(sources: &[Source]) -> ReadResult {
    let mut result = ReadResult::default();
    for source in sources {
        match imp::read_source(source) {
            Some((entries, skipped)) => {
                result.entries.extend(entries);
                result.skipped += skipped;
            }
            None => result.unreadable.push(source.view),
        }
    }
    result
}

/// 등록 키 하나를 다시 읽은 결과(설계 3.1 등록 관찰의 바탕).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyRead {
    Present(Box<RawValues>),
    /// 키를 열려 했고 "없음" 오류를 받았다(`Uninstall` 키 자체가 없는 경우 포함).
    Absent,
    /// 그 밖의 오류. 읽기 실패를 "없음"으로 취급하지 않는다(설계 2.1).
    Unknown,
}

/// `source` 아래의 하위 키 `key_name` 하나를 읽는다.
pub fn read_key(source: &Source, key_name: &OsStr) -> KeyRead {
    imp::read_key(source, key_name)
}

#[cfg(windows)]
mod imp {
    use super::{KeyRead, Root, Source};
    use crate::delete::sync::registry_text;
    use crate::programs::{RawEntry, RawValues, View};
    use std::ffi::{OsStr, OsString};
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows_sys::Win32::Foundation::{
        ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS,
    };
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY,
        REG_EXPAND_SZ, REG_ROUTINE_FLAGS, REG_SAM_FLAGS, REG_VALUE_TYPE, RRF_NOEXPAND,
        RRF_RT_REG_DWORD, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW,
        RegGetValueW, RegOpenKeyExW,
    };

    fn wide(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(Some(0)).collect()
    }

    struct Key(HKEY);
    impl Drop for Key {
        fn drop(&mut self) {
            // SAFETY: `RegOpenKeyExW`가 연 키를 한 번만 닫는다.
            unsafe { RegCloseKey(self.0) };
        }
    }

    /// 뷰에 맞는 접근 권한. HKCU는 뷰 플래그가 필요 없지만 붙여도 무해하다(테스트가 HKCU 아래를 64·32 뷰로 읽는다).
    fn access(view: View) -> REG_SAM_FLAGS {
        match view {
            View::Hklm64 => KEY_READ | KEY_WOW64_64KEY,
            View::Hklm32 => KEY_READ | KEY_WOW64_32KEY,
            View::Hkcu => KEY_READ,
        }
    }

    /// 읽기 전용으로 연다. 없으면 `Some(None)`, 오류는 `None`.
    fn open(parent: HKEY, name: &OsStr, view: View) -> Option<Option<Key>> {
        let name = wide(name);
        let mut raw: HKEY = std::ptr::null_mut();
        // SAFETY: 0으로 끝나는 키 이름, 출력은 지역 변수.
        let status = unsafe { RegOpenKeyExW(parent, name.as_ptr(), 0, access(view), &mut raw) };
        match status {
            ERROR_SUCCESS => Some(Some(Key(raw))),
            ERROR_FILE_NOT_FOUND => Some(None),
            _ => None,
        }
    }

    fn root(source: &Source) -> HKEY {
        match source.root {
            Root::LocalMachine => HKEY_LOCAL_MACHINE,
            Root::CurrentUser => HKEY_CURRENT_USER,
        }
    }

    pub fn read_key(source: &Source, key_name: &OsStr) -> KeyRead {
        let uninstall = match open(root(source), OsStr::new(&source.path), source.view) {
            Some(Some(key)) => key,
            Some(None) => return KeyRead::Absent,
            None => return KeyRead::Unknown,
        };
        match open(uninstall.0, key_name, source.view) {
            Some(Some(key)) => KeyRead::Present(Box::new(values(&key))),
            Some(None) => KeyRead::Absent,
            None => KeyRead::Unknown,
        }
    }

    pub fn read_source(source: &Source) -> Option<(Vec<RawEntry>, u32)> {
        let Some(uninstall) = open(root(source), OsStr::new(&source.path), source.view)? else {
            return Some((Vec::new(), 0));
        };
        let mut entries = Vec::new();
        let mut skipped = 0u32;
        for index in 0u32.. {
            // 키 이름은 최대 255자다.
            let mut name = vec![0u16; 256];
            let mut len = name.len() as u32;
            // SAFETY: 이름 버퍼와 그 길이(문자 수)를 함께 넘기고, 나머지 출력은 null이다.
            let status = unsafe {
                RegEnumKeyExW(
                    uninstall.0,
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
                // 열거 도중 다른 프로그램이 키를 바꾸면 순번이 어긋날 수 있다. 그 키는 건너뛴다.
                _ => {
                    skipped += 1;
                    continue;
                }
            }
            let key_name = OsString::from_wide(&name[..len as usize]);
            match open(uninstall.0, &key_name, source.view) {
                Some(Some(key)) => entries.push(RawEntry {
                    view: source.view,
                    key_name,
                    values: values(&key),
                }),
                // 열거와 열기 사이에 지워졌다.
                Some(None) => {}
                None => skipped += 1,
            }
        }
        Some((entries, skipped))
    }

    fn values(key: &Key) -> RawValues {
        RawValues {
            display_name: label(key, "DisplayName"),
            display_version: label(key, "DisplayVersion"),
            publisher: label(key, "Publisher"),
            install_date: label(key, "InstallDate"),
            estimated_size: dword(key, "EstimatedSize"),
            install_location: text(key, "InstallLocation"),
            uninstall_string: text(key, "UninstallString"),
            windows_installer: dword(key, "WindowsInstaller"),
            no_remove: dword(key, "NoRemove"),
            system_component: dword(key, "SystemComponent"),
            parent_key_name: label(key, "ParentKeyName"),
            release_type: label(key, "ReleaseType"),
        }
    }

    /// 실행에 쓸 수 있는 문자열 값(`UninstallString`, `InstallLocation`). 중간 NUL은 형식 오류다.
    fn text(key: &Key, value: &str) -> Option<OsString> {
        string(key, value, true)
    }

    /// 표시용 문자열 값. Windows처럼 첫 NUL까지만 쓴다. 이름 뒤에 NUL과 다른 글자를 붙여 등록하는
    /// 프로그램이 있다(이 PC에서 확인).
    fn label(key: &Key, value: &str) -> Option<OsString> {
        string(key, value, false)
    }

    /// `REG_SZ`와 `REG_EXPAND_SZ`만 받는다. 없음·형식 오류·빈 값은 `None`. `strict`면 중간 NUL도 `None`.
    ///
    /// 먼저 펼치지 않은 원래 값과 형식을 읽어 검사한다. `REG_EXPAND_SZ`이면 `RegGetValueW`에 펼쳐
    /// 달라고 다시 읽는데, 이때 돌려주는 크기는 펼치기 **전** 길이이고 버퍼의 첫 NUL 뒤에는 원래 값의
    /// 남은 글자가 남는다(이 PC에서 확인). 그래서 펼친 값은 첫 NUL까지만 쓴다.
    fn string(key: &Key, value: &str, strict: bool) -> Option<OsString> {
        let value = wide(OsStr::new(value));
        let (raw, len, kind) = get(
            key,
            &value,
            RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND,
        )?;
        let text = if strict {
            registry_text(&raw, len)?
        } else {
            let units = raw.get(..len / 2)?;
            let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
            if end == 0 {
                return None;
            }
            OsString::from_wide(&units[..end])
        };
        if kind != REG_EXPAND_SZ {
            return Some(text);
        }
        let (expanded, _, _) = get(key, &value, RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ)?;
        let end = expanded.iter().position(|&u| u == 0)?;
        (end > 0).then(|| OsString::from_wide(&expanded[..end]))
    }

    /// `RegGetValueW` 한 번(버퍼가 모자라면 늘려 다시). (버퍼, 채운 바이트 수, 형식). 실패는 `None`.
    fn get(
        key: &Key,
        value: &[u16],
        flags: REG_ROUTINE_FLAGS,
    ) -> Option<(Vec<u16>, usize, REG_VALUE_TYPE)> {
        let mut buf = vec![0u16; 512];
        for _ in 0..4 {
            let mut size = (buf.len() * 2) as u32;
            let mut kind: REG_VALUE_TYPE = 0;
            // SAFETY: 0으로 끝나는 값 이름, 버퍼와 그 바이트 수, 형식 출력은 지역 변수.
            let status = unsafe {
                RegGetValueW(
                    key.0,
                    std::ptr::null(),
                    value.as_ptr(),
                    flags,
                    &mut kind,
                    buf.as_mut_ptr().cast(),
                    &mut size,
                )
            };
            match status {
                ERROR_SUCCESS => return Some((buf, size as usize, kind)),
                // 펼친 값은 원래 길이보다 길 수 있어 여유를 둔다.
                ERROR_MORE_DATA => buf.resize((size as usize).div_ceil(2) * 2 + 1, 0),
                _ => return None,
            }
        }
        None
    }

    /// DWORD 값. 없음·형식 오류는 `None`.
    fn dword(key: &Key, value: &str) -> Option<u32> {
        let value = wide(OsStr::new(value));
        let mut data = 0u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        // SAFETY: 0으로 끝나는 값 이름, `data`는 `size` 바이트를 쓸 수 있다. 형식은 REG_DWORD만 받는다.
        let status = unsafe {
            RegGetValueW(
                key.0,
                std::ptr::null(),
                value.as_ptr(),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                (&mut data as *mut u32).cast(),
                &mut size,
            )
        };
        (status == ERROR_SUCCESS && size == 4).then_some(data)
    }
}

#[cfg(not(windows))]
mod imp {
    use super::{KeyRead, Source};
    use crate::programs::RawEntry;
    use std::ffi::OsStr;

    pub fn read_key(_source: &Source, _key_name: &OsStr) -> KeyRead {
        KeyRead::Unknown
    }

    pub fn read_source(_source: &Source) -> Option<(Vec<RawEntry>, u32)> {
        None
    }
}
