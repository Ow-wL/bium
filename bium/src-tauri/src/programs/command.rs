//! 제거 명령 해석(v0.7 설계 2.2, 2.4의 1·2번 조건). 모두 순수 함수다: 파일을 열거나 프로그램을 실행하지 않고
//! 문자열만으로 결과가 정해진다. 셸 규칙(`^`, `%`, `&` 등)은 쓰지 않는다.
//!
//! 해석·검증에 실패하면 그 이유(`Fallback`)를 돌려주고, 화면은 실행 대신 Windows 설정의 "설치된 앱"을 연다.

use serde::Serialize;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// 비움이 실행하지 않고 Windows 설정으로 넘기는 이유. JSON 모양: `{ "kind": "exeBoundary" }`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Fallback {
    /// 명령에 유니코드로 읽을 수 없는 글자가 있다.
    NotText,
    /// 명령이 비었다.
    Empty,
    /// 여는 따옴표만 있다.
    UnclosedQuote,
    /// 닫는 따옴표 바로 뒤에 공백 없이 글자가 붙었다.
    NoSpaceAfterQuote,
    /// 따옴표 없는 명령에서 실행 파일이 끝나는 `.exe` 자리가 없거나 둘 이상이다.
    ExeBoundary,
    /// 실행 파일이 `X:\...` 형태의 절대 경로가 아니다(UNC, 상대 경로, `\\?\`, 대체 데이터 스트림, `..` 등).
    BadPath,
    /// 실행 파일의 확장자가 `.exe`가 아니다.
    NotExe,
    /// `cmd`, `rundll32`처럼 다른 것을 대신 실행하는 프로그램이다(호환성 규칙이지 보안 경계가 아니다).
    Launcher,
    /// 실행 파일이 없다.
    FileMissing,
    /// 실행 파일이 일반 파일이 아니다(폴더, 링크 같은 재분석 지점).
    NotPlainFile,
    /// 실제로 열린 파일의 경로가 명령의 경로와 다르다(상위 폴더의 정션, 별칭 드라이브, 짧은 이름 등).
    PathMismatch,
    /// 이 PC의 고정 드라이브(NTFS)에 있지 않다.
    NotLocalDrive,
    /// 실행 파일을 확인하지 못했다(권한 등).
    FileCheckFailed,
    /// MSI 등록인데 키 이름이 제품 코드(`{GUID}`)가 아니다.
    MsiKeyNotGuid,
    /// 명령에 든 제품 코드가 키 이름과 다르거나 둘 이상이다.
    MsiCodeMismatch,
    /// Windows Installer가 그 제품이 설치돼 있다고 답하지 않는다.
    MsiNotInstalled,
    /// 여러 설치 방식(컴퓨터 전체·사용자별)에 설치돼 있거나, 등록 위치와 맞지 않는 방식에 설치돼 있다.
    MsiContextMismatch,
    /// Windows Installer에 묻지 못했다.
    MsiCheckFailed,
    /// 시스템 폴더의 `msiexec.exe`를 확인하지 못했다.
    MsiexecCheckFailed,
}

/// 일반 실행 파일 명령을 나눈 결과.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExeCommand {
    pub exe: PathBuf,
    /// 실행 파일에 그대로 넘길 인수(앞 공백만 벗김). 비움은 다시 해석하지 않는다.
    pub args: String,
}

/// 다른 프로그램·스크립트를 대신 실행하는 Windows 기본 프로그램(설계 2.2-4). 이름을 바꾼 실행기까지 막지는 못한다.
const LAUNCHERS: [&str; 11] = [
    "cmd",
    "powershell",
    "pwsh",
    "wscript",
    "cscript",
    "mshta",
    "rundll32",
    "regsvr32",
    "conhost",
    "explorer",
    "msiexec",
];

/// `UninstallString`을 실행 파일과 인수로 나누고 문자열만으로 검증한다(설계 2.2의 1~4번 중 파일을 열지 않는 부분).
///
/// 1. 앞뒤 공백을 벗긴다.
/// 2. `"`로 시작하면 다음 `"`까지가 실행 파일이고, 그 뒤는 공백 하나 이상 다음의 인수다.
/// 3. 따옴표가 없으면 `.exe` 뒤에 공백이나 끝이 오는 자리가 **정확히 하나**일 때만 거기서 나눈다.
///    끊는 자리를 `.exe` 글자로만 정하므로 `C:\Program Files\...`를 `C:\Program`에서 자르는 일이 없다.
pub fn parse_exe(command: &OsStr) -> Result<ExeCommand, Fallback> {
    let text = command.to_str().ok_or(Fallback::NotText)?.trim();
    if text.is_empty() {
        return Err(Fallback::Empty);
    }
    let (exe, rest) = if let Some(after) = text.strip_prefix('"') {
        let end = after.find('"').ok_or(Fallback::UnclosedQuote)?;
        let rest = &after[end + 1..];
        if rest.chars().next().is_some_and(|c| !c.is_whitespace()) {
            return Err(Fallback::NoSpaceAfterQuote);
        }
        (&after[..end], rest)
    } else {
        let ends = exe_ends(text);
        let [end] = ends.as_slice() else {
            return Err(Fallback::ExeBoundary);
        };
        (&text[..*end], &text[*end..])
    };
    let exe = PathBuf::from(exe);
    check_exe_path(&exe)?;
    if is_launcher(&exe) {
        return Err(Fallback::Launcher);
    }
    Ok(ExeCommand {
        exe,
        args: rest.trim_start().to_string(),
    })
}

/// 대소문자를 무시한 `.exe` 뒤에 공백이나 문자열 끝이 오는 자리들(`.exe` 바로 뒤의 바이트 위치).
fn exe_ends(text: &str) -> Vec<usize> {
    let bytes = text.as_bytes();
    (0..bytes.len().saturating_sub(3))
        .filter(|&i| bytes[i..i + 4].eq_ignore_ascii_case(b".exe"))
        .map(|i| i + 4)
        // `.exe`는 ASCII라 그 앞뒤는 항상 글자 경계다.
        .filter(|&end| text[end..].chars().next().is_none_or(char::is_whitespace))
        .collect()
}

/// 실행 파일 경로의 문자열 검사: `X:\...` 형태(v0.5 경로 규칙)이고 확장자가 `.exe`.
pub fn check_exe_path(exe: &Path) -> Result<(), Fallback> {
    crate::delete::path::parse(exe).ok_or(Fallback::BadPath)?;
    let is_exe = exe
        .extension()
        .and_then(OsStr::to_str)
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"));
    if is_exe {
        Ok(())
    } else {
        Err(Fallback::NotExe)
    }
}

/// 파일 이름이 대리 실행기인지(대소문자 무시).
fn is_launcher(exe: &Path) -> bool {
    exe.file_stem()
        .and_then(OsStr::to_str)
        .is_some_and(|stem| LAUNCHERS.iter().any(|l| stem.eq_ignore_ascii_case(l)))
}

/// `{8-4-4-4-12}` 형태의 GUID인지(16진수, 대소문자 무시).
pub fn is_guid(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 38
        && bytes[0] == b'{'
        && bytes[37] == b'}'
        && bytes[1..37].iter().enumerate().all(|(i, &b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

/// 문자열 안의 GUID들(`{...}` 38자).
fn guids_in(text: &str) -> Vec<&str> {
    text.match_indices('{')
        .filter_map(|(i, _)| text.get(i..i + 38))
        .filter(|candidate| is_guid(candidate))
        .collect()
}

/// 명령이 `msiexec`를 부르는지: 첫 토큰(따옴표면 따옴표 안)의 파일 이름이 `msiexec` 또는 `msiexec.exe…`.
fn calls_msiexec(command: &str) -> bool {
    let text = command.trim();
    let first = match text.strip_prefix('"') {
        Some(after) => after.split('"').next().unwrap_or(""),
        None => text.split(char::is_whitespace).next().unwrap_or(""),
    };
    let name = first.rsplit('\\').next().unwrap_or("").to_ascii_lowercase();
    name == "msiexec" || name.starts_with("msiexec.exe") || name.starts_with("msiexec/")
}

/// MSI로 처리할 등록인지와 그 제품 코드(설계 2.4의 1·2번).
///
/// - `None`: MSI 등록이 아니다(`WindowsInstaller≠1`이고 명령이 `msiexec`를 부르지 않음). 일반 실행 파일로 해석한다.
/// - `Some(Ok(코드))`: 키 이름이 GUID이고, 명령에 GUID가 있으면 하나뿐이며 키 이름과 같다. 코드는 대문자.
/// - `Some(Err(_))`: MSI 등록인데 조건이 어긋난다. 설정 화면으로 넘긴다.
pub fn msi_code(
    key_name: &OsStr,
    windows_installer: Option<u32>,
    command: Option<&OsStr>,
) -> Option<Result<String, Fallback>> {
    let command = command.map(|c| c.to_str().ok_or(Fallback::NotText));
    let calls = matches!(command, Some(Ok(text)) if calls_msiexec(text));
    if windows_installer != Some(1) && !calls {
        return None;
    }
    Some((|| {
        let key = key_name
            .to_str()
            .filter(|k| is_guid(k))
            .ok_or(Fallback::MsiKeyNotGuid)?;
        if let Some(command) = command {
            match guids_in(command?).as_slice() {
                [] => {}
                [code] if code.eq_ignore_ascii_case(key) => {}
                _ => return Err(Fallback::MsiCodeMismatch),
            }
        }
        Ok(key.to_ascii_uppercase())
    })())
}
