//! 삭제(휴지통 이동, v0.5). 설계: `docs/design/v0.5-delete.md`.
//!
//! 지금까지 들어온 부분(구현 1단계): 보호 정책(설계 3장), 드라이브·볼륨 판정(3.3), 휴지통 설정 사전 차단(4장).
//! 모두 "막을지"만 판단하고 파일을 바꾸지 않는다. 휴지통 이동과 앱 명령 연결은 다음 단계에서 들어온다.
// 다음 단계에서 명령에 연결할 때까지 앱 코드에서는 아직 쓰지 않는다(테스트에서만 쓴다).
#![allow(dead_code)]

pub mod bin_settings;
pub mod path;
pub mod policy;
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
