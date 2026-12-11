//! 삭제 정책용 경로 다루기(설계 3.1).
//!
//! 기존 `scan::system_paths::is_within`은 주의 표시·중복 찾기용이라 `to_string_lossy`로 문자열을 바꿔
//! 비교한다(짝이 맞지 않는 UTF-16 이름이 `?`로 바뀌어 서로 다른 이름이 같게 보일 수 있다).
//! 삭제 정책은 이름을 바꾸지 않고 UTF-16 그대로, 구성 요소 단위로 비교한다.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// Windows의 `MAX_PATH`. 이 길이 이상인 경로는 v0.5에서 지우지 않는다(설계 3.5).
pub const MAX_PATH: usize = 260;

/// `X:\...` 형태의 절대 경로를 이루는 드라이브 문자(대문자)와 이름들.
#[derive(Debug)]
pub struct DrivePath {
    pub letter: u8,
    pub names: Vec<OsString>,
}

/// 원래 UTF-16을 그대로 검사해 `X:\이름\이름...` 형태만 받는다(끝의 `\` 하나는 허용).
///
/// `Path::components()`는 중간의 `.`을 조용히 지우고 `/`도 구분자로 보므로 쓰지 않는다.
/// 받지 않는 것: 상대 경로(`C:foo`), UNC(`\\server\share`), `\\?\`·`\\.\` 경로, `/` 구분자,
/// 빈 이름(`\\` 연속), `.`·`..`, 제어 문자, `<>:"/|?*`(`:`는 대체 데이터 스트림 구분자),
/// 공백이나 `.`으로 끝나는 이름(Win32가 끝을 잘라 다른 이름으로 바꾼다).
pub fn parse(path: &Path) -> Option<DrivePath> {
    let wide = imp::to_wide(path.as_os_str());
    let letter = u8::try_from(*wide.first()?)
        .ok()
        .filter(u8::is_ascii_alphabetic)?;
    if wide.get(1) != Some(&u16::from(b':')) || wide.get(2) != Some(&u16::from(b'\\')) {
        return None;
    }
    let mut rest = &wide[3..];
    // 끝의 `\` 하나는 허용한다. 단 `C:\\`처럼 그 앞이 비면 빈 이름이다.
    if let Some(stripped) = rest.strip_suffix(&[u16::from(b'\\')]) {
        if stripped.is_empty() {
            return None;
        }
        rest = stripped;
    }
    let mut names = Vec::new();
    if !rest.is_empty() {
        for name in rest.split(|&c| c == u16::from(b'\\')) {
            if !valid_name(name) {
                return None;
            }
            names.push(imp::from_wide(name));
        }
    }
    Some(DrivePath {
        letter: letter.to_ascii_uppercase(),
        names,
    })
}

fn valid_name(name: &[u16]) -> bool {
    let dot = u16::from(b'.');
    let Some(&last) = name.last() else {
        return false;
    };
    if name == [dot] || name == [dot, dot] || last == dot || last == u16::from(b' ') {
        return false;
    }
    name.iter()
        .all(|&c| c >= 0x20 && !b"<>:\"/|?*".iter().any(|&bad| c == u16::from(bad)))
}

/// Windows 파일 이름 규칙대로 대소문자를 무시하고 두 이름이 같은지(`CompareStringOrdinal`).
/// 문자열을 바꾸지 않고 UTF-16 코드 단위 그대로 넘긴다. 비교 자체가 실패하면 `None`
/// (부르는 쪽이 "같음"이나 "다름" 중 안전한 쪽으로 처리한다).
pub fn same_name(a: &OsStr, b: &OsStr) -> Option<bool> {
    imp::same_name(a, b)
}

/// `path`가 `base`와 같거나 그 아래인지. 둘 중 하나가 `X:\...` 형태가 아니면 `Some(false)`,
/// 이름 비교가 실패하면 `None`.
pub fn is_within(path: &Path, base: &Path) -> Option<bool> {
    let (Some(path), Some(base)) = (parse(path), parse(base)) else {
        return Some(false);
    };
    if path.letter != base.letter || path.names.len() < base.names.len() {
        return Some(false);
    }
    for (b, p) in base.names.iter().zip(&path.names) {
        if !same_name(b, p)? {
            return Some(false);
        }
    }
    Some(true)
}

pub fn same_path(a: &Path, b: &Path) -> Option<bool> {
    Some(is_within(a, b)? && is_within(b, a)?)
}

/// UTF-16 코드 단위로 센 경로 길이.
pub fn utf16_len(path: &Path) -> usize {
    imp::to_wide(path.as_os_str()).len()
}

/// `\\?\C:\...`를 `C:\...`로 바꾼다(`GetFinalPathNameByHandleW`가 붙이는 접두사). 나머지 부분은 손대지 않는다.
/// 결과가 `parse`를 통과하지 않으면(`\\?\UNC\...`, `\\?\Volume{...}\...`, 이상한 이름) `None`.
pub fn strip_verbatim(path: &Path) -> Option<PathBuf> {
    let wide = imp::to_wide(path.as_os_str());
    let prefix: Vec<u16> = r"\\?\".encode_utf16().collect();
    let rest = PathBuf::from(imp::from_wide(wide.strip_prefix(prefix.as_slice())?));
    parse(&rest).map(|_| rest)
}

#[cfg(windows)]
mod imp {
    use super::{OsStr, OsString};
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows_sys::Win32::Globalization::{CSTR_EQUAL, CompareStringOrdinal};

    pub fn to_wide(s: &OsStr) -> Vec<u16> {
        s.encode_wide().collect()
    }

    pub fn from_wide(wide: &[u16]) -> OsString {
        OsString::from_wide(wide)
    }

    pub fn same_name(a: &OsStr, b: &OsStr) -> Option<bool> {
        let a = to_wide(a);
        let b = to_wide(b);
        let a_len = i32::try_from(a.len()).ok()?;
        let b_len = i32::try_from(b.len()).ok()?;
        // SAFETY: 두 버퍼와 길이가 정확히 맞는다(0으로 끝날 필요 없음). 마지막 인자 1 = 대소문자 무시.
        let result = unsafe { CompareStringOrdinal(a.as_ptr(), a_len, b.as_ptr(), b_len, 1) };
        // 0은 실패(잘못된 인자)다. 같음/다름과 구분한다.
        (result != 0).then_some(result == CSTR_EQUAL)
    }
}

#[cfg(not(windows))]
mod imp {
    use super::{OsStr, OsString};

    pub fn to_wide(s: &OsStr) -> Vec<u16> {
        s.to_string_lossy().encode_utf16().collect()
    }
    pub fn from_wide(wide: &[u16]) -> OsString {
        String::from_utf16_lossy(wide).into()
    }
    pub fn same_name(a: &OsStr, b: &OsStr) -> Option<bool> {
        Some(a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn within(a: &str, b: &str) -> bool {
        is_within(Path::new(a), Path::new(b)).unwrap()
    }

    #[test]
    fn parse_accepts_only_plain_drive_paths() {
        let p = parse(Path::new(r"c:\Users\me\a.txt")).unwrap();
        assert_eq!(p.letter, b'C');
        assert_eq!(p.names, ["Users", "me", "a.txt"]);
        assert!(parse(Path::new(r"C:\")).unwrap().names.is_empty());
        assert_eq!(parse(Path::new(r"C:\a\")).unwrap().names, ["a"]);
        for bad in [
            r"C:relative\a",
            r"C:",
            r"\\server\share\a",
            r"\\?\C:\a",
            r"\\?\Volume{0000}\a",
            r"\\.\C:",
            r"C:\a\..\b",
            r"C:\a\.\b",
            r"C:\a\.",
            r"C:\a\\b",
            r"C:\\",
            r"C:\a\\",
            r"C:\a/b",
            r"C:/a",
            r"C:\a\b:stream",
            r"C:\a\name.",
            r"C:\a\name ",
            r"C:\a\b?",
            r"C:\a\b*",
            "C:\\a\\b\u{1}",
            r"relative\a",
            r"\rooted",
            "",
        ] {
            assert!(parse(Path::new(bad)).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn names_compare_ignoring_case_without_lossy_conversion() {
        let same = |a: &str, b: &str| same_name(OsStr::new(a), OsStr::new(b)).unwrap();
        assert!(same("Windows", "WINDOWS"));
        assert!(same("Ärger", "ärger"));
        assert!(!same("Windows", "WindowsBackup"));
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStringExt;
            // 짝이 맞지 않는 서로 다른 UTF-16 값 두 개. 손실 변환이면 둘 다 U+FFFD가 돼 같아 보인다.
            let a = OsString::from_wide(&[0xD800, u16::from(b'a')]);
            let b = OsString::from_wide(&[0xD801, u16::from(b'a')]);
            assert_eq!(a.to_string_lossy(), b.to_string_lossy());
            assert_eq!(same_name(&a, &b), Some(false));
            // parse도 그 이름을 바꾸지 않고 보존한다.
            let mut path = OsString::from(r"C:\");
            path.push(&a);
            assert_eq!(parse(Path::new(&path)).unwrap().names, [a]);
        }
    }

    #[test]
    fn within_is_component_wise() {
        assert!(within(r"c:\windows\System32\x.dll", r"C:\Windows"));
        assert!(within(r"C:\Windows\", r"C:\Windows"));
        assert!(!within(r"C:\WindowsBackup\x", r"C:\Windows"));
        assert!(!within(r"D:\Windows\x", r"C:\Windows"));
        assert!(!within(r"\\?\C:\Windows\x", r"C:\Windows"));
        assert!(!within(r"C:\Windows\.\x", r"C:\Windows"));
        assert_eq!(
            same_path(Path::new(r"C:\Temp\"), Path::new(r"c:\TEMP")),
            Some(true)
        );
        assert_eq!(
            same_path(Path::new(r"C:\Temp\a"), Path::new(r"C:\Temp")),
            Some(false)
        );
    }

    #[cfg(windows)]
    #[test]
    fn strip_verbatim_keeps_only_drive_paths() {
        assert_eq!(
            strip_verbatim(Path::new(r"\\?\C:\Users\me")).unwrap(),
            Path::new(r"C:\Users\me")
        );
        assert!(strip_verbatim(Path::new(r"\\?\UNC\server\share")).is_none());
        assert!(strip_verbatim(Path::new(r"\\?\Volume{1234}\a")).is_none());
        assert!(strip_verbatim(Path::new(r"\\?\C:\a\name.")).is_none());
        assert!(strip_verbatim(Path::new(r"C:\plain")).is_none());
    }

    #[test]
    fn length_counts_utf16_units() {
        assert_eq!(utf16_len(Path::new(r"C:\a")), 4);
        // 이모지 하나는 UTF-16 두 단위다.
        assert_eq!(utf16_len(Path::new("C:\\\u{1F600}")), 5);
    }
}
