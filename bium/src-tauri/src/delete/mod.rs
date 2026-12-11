//! 삭제(휴지통 이동, v0.5). 설계: `docs/design/v0.5-delete.md`.
//!
//! 지금까지 들어온 부분:
//! - 1단계: 보호 정책(설계 3장), 드라이브·볼륨 판정(3.3), 휴지통 설정 사전 차단(4장).
//! - 2단계: 동기화 폴더(3.4), 파일 자체 조건(3.5), 상위 폴더 링크(3.1), 스냅샷·재확인(5.1, 5.2),
//!   한 항목의 판정 순서(`check`), 휴지통 이동 결과 판정(5.3, `outcome`).
//! - 3단계: 삭제 기록(6장, `journal`). 앱 로컬 데이터 폴더의 기록 파일만 쓴다.
//!
//! 여기까지는 사용자 파일을 바꾸지 않는다. 휴지통 이동 호출과 앱 명령 연결은 다음 단계에서 들어온다.
// 다음 단계에서 명령에 연결할 때까지 앱 코드에서는 아직 쓰지 않는다(테스트에서만 쓴다).
#![allow(dead_code)]

pub mod bin_settings;
pub mod check;
pub mod fileinfo;
pub mod journal;
pub mod outcome;
pub mod path;
pub mod policy;
pub mod snapshot;
pub mod sync;
pub mod volume;

use serde::Serialize;

/// 항목을 지울 수 없는 이유. 화면에서 번역할 수 있도록 문장 대신 종류만 담는다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "detail", rename_all = "camelCase")]
pub enum BlockReason {
    /// 보호 경로 안(또는 보호 폴더 자체).
    Protected(Protect),
    /// 필수 보호 경로(Windows, 프로필 등)의 위치를 알아내지 못했다. 이때는 아무것도 지우지 않는다.
    ProtectedRootsUnavailable,
    /// `X:\...` 형태가 아닌 경로(네트워크, `\\?\`, 상대 경로 등).
    UnsupportedPath,
    /// 경로가 260자 이상.
    PathTooLong,
    /// 스캔이 기록한 경로와 파일을 열어 얻은 실제 경로가 다르다(중간에 링크·별칭·짧은 이름 등).
    PathMismatch,
    /// 실제 경로를 확인하지 못했다(열 수 없음, 이름 비교 실패 등).
    PathUnverified,
    /// 고정 디스크가 아님(이동식, 네트워크, CD 등).
    NotFixedDrive,
    /// NTFS가 아닌 파일 시스템.
    NotNtfs,
    /// USB로 연결된 디스크.
    UsbDrive,
    /// 내장 디스크로 확인되지 않는 연결 방식(알 수 없음, SD 카드, 1394, iSCSI 등).
    UnsupportedDiskBus,
    /// `subst` 같은 가상·별칭 드라이브.
    AliasDrive,
    /// 드라이브 종류를 확인하지 못했다.
    VolumeCheckFailed,
    /// 정책(`NoRecycleFiles`)으로 휴지통을 쓰지 않는다.
    RecycleBinDisabledByPolicy,
    /// 이 드라이브의 휴지통 설정이 "휴지통으로 이동하지 않고 바로 제거"다.
    RecycleBinDisabled,
    /// 파일이 휴지통 최대 크기보다 크다.
    TooBigForRecycleBin,
    /// 휴지통 설정을 읽지 못했다(권한·형식 오류).
    RecycleBinSettingsUnreadable,
    /// 동기화 폴더(OneDrive 등) 안.
    SyncFolder,
    /// 동기화 폴더인지 확인하지 못했다.
    SyncCheckFailed,
    /// 클라우드 파일 속성(온라인 전용, 항상 유지 등)이 있다.
    CloudFile,
    /// 파일이 아니다(폴더).
    NotAFile,
    /// 링크나 재분석 지점 자체.
    LinkOrReparsePoint,
    /// 경로 중간의 폴더가 링크·정션·마운트 지점이다.
    LinkInPath,
    /// 하드 링크가 둘 이상이다(한 이름만 옮겨져 공간이 비지 않는다).
    HardLinked,
    /// 시스템 속성 파일.
    SystemFile,
    /// 파일을 열 수 없어 확인하지 못했다(권한, 다른 프로그램이 사용 중 등).
    CannotOpen,
}

/// 어떤 보호 규칙에 걸렸는지(설계 3.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Protect {
    // 자체와 하위 전체
    Windows,
    ProgramFiles,
    ProgramData,
    /// 사용자별 프로그램 설치 위치(`AppData\Local\Programs`).
    UserPrograms,
    /// 이 앱의 설치 폴더나 설정 폴더.
    BiumApp,
    /// 다른 사용자의 프로필.
    OtherUserProfile,
    /// 각 볼륨의 휴지통, System Volume Information, 부팅·복구 위치, 페이지 파일 등.
    VolumeSystem,
    // 자체만
    DriveRoot,
    UsersFolder,
    PublicProfile,
    Profile,
    KnownFolder,
    ScanRoot,
}

#[cfg(test)]
mod tests {
    /// 설계 5.3: 삭제 모듈의 제품 코드에는 영구 삭제로 이어지는 API가 없다(테스트 준비 코드는 제외).
    /// 소스 문자열 검사라 완전한 증명은 아니지만, 실수로 들어오는 것을 막는다.
    #[test]
    fn no_permanent_delete_api_in_product_code() {
        const FORBIDDEN: [&str; 8] = [
            "DeleteFile",
            "RemoveDirectory",
            "remove_file",
            "remove_dir",
            "IFileOperation",
            "SHFileOperation",
            "FILE_FLAG_DELETE_ON_CLOSE",
            "FileDispositionInfo",
        ];
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/delete");
        let mut checked = 0;
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            let source = std::fs::read_to_string(&path).unwrap();
            // 첫 테스트 모듈 앞까지가 제품 코드다.
            let product = source
                .find("#[cfg(test)]")
                .into_iter()
                .chain(source.find("#[cfg(all(test"))
                .min()
                .map_or(source.as_str(), |end| &source[..end]);
            // 설명 주석(`//`로 시작하는 줄)은 빼고 본다.
            let code: Vec<&str> = product
                .lines()
                .filter(|line| !line.trim_start().starts_with("//"))
                .collect();
            for word in FORBIDDEN {
                assert!(
                    !code.iter().any(|line| line.contains(word)),
                    "{}: {word}",
                    path.display()
                );
            }
            checked += 1;
        }
        assert!(checked >= 10, "검사한 파일 {checked}개");
    }
}
