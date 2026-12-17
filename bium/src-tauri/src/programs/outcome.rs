//! 실행 결과와 판정(v0.7 설계 3장). 판정은 순수 함수다: **작업 결과**(프로세스에서 얻은 것)와 **등록 관찰**
//! (레지스트리·Windows Installer에서 얻은 것)을 따로 받아 합친다. 등록 키가 사라진 것만으로 취소·실패를 덮지 않는다.

use super::plan::{MsiContext, Plan, Probe};
use super::registry::{self, KeyRead, Source};
use serde::Serialize;

/// 호출하지 않은 이유.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum NotStartedReason {
    /// 확인 창 뒤 실행 파일이 바뀌었다(경로·파일 ID·크기·시각 중 하나).
    ExeChanged,
    /// 호출 직전 실행 파일을 다시 열어 확인하지 못했다(다른 프로그램이 쓰는 중 등).
    ExeCheckFailed,
    /// 관리자 권한이 필요한 프로그램이다(HKCU 등록은 현재 권한으로만 실행한다, `ERROR_ELEVATION_REQUIRED`).
    ElevationRequired,
    /// 실행하지 못했다(Win32 오류 코드는 `code`).
    LaunchFailed,
}

/// 첫 프로세스가 띄운 프로세스(작업 개체 안)를 끝까지 기다렸는지.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Children {
    /// 작업 개체의 프로세스가 모두 끝났다(작업 개체가 없는 셸 실행은 첫 프로세스가 곧 추적 범위다).
    Finished,
    /// 남아 있었지만 사용자가 기다리지 않고 확인하기를 골랐다.
    NotWaited,
    /// 작업 개체를 조회하지 못했다.
    Unknown,
}

/// 작업 결과(설계 3.1). JSON 모양: `{ "kind": "exited", "code": 0, "children": "finished" }`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum JobResult {
    NotStarted {
        reason: NotStartedReason,
        code: Option<u32>,
    },
    /// UAC 창에서 거절했다(`ERROR_CANCELLED`).
    ElevationDeclined,
    /// 실행한 첫 프로세스가 끝났다. `code`는 그 프로세스의 종료 코드(못 얻었으면 없음). 자식을 끝까지 기다리지
    /// 못했어도 이미 얻은 종료 코드는 그대로 남긴다(MSI 취소·실패·다시 시작 필요를 잃지 않게).
    Exited {
        code: Option<u32>,
        children: Children,
    },
    /// 셸이 프로세스 핸들을 주지 않았다(끝났는지 알 수 없다).
    NoHandle,
    /// 기다리다 실패했다.
    WaitFailed,
}

/// 등록 관찰(설계 3.1). 같은 뷰·키 이름으로만 본다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RegState {
    /// 있고 계획 때 값과 같다.
    Present,
    /// 있지만 값이 다르다.
    Changed,
    /// 키를 열려 했고 "없음" 오류를 받았다.
    Absent,
    /// 그 밖의 오류(없음으로 치지 않는다).
    Unknown,
}

/// MSI 제품이 계획 때의 설치 방식에 아직 설치돼 있는지.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum MsiState {
    Installed,
    NotInstalled,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Observation {
    pub registry: RegState,
    /// MSI 계획일 때만.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub msi: Option<MsiState>,
}

/// 판정(설계 3.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Verdict {
    Removed,
    RebootPending,
    Cancelled,
    Failed,
    NotConfirmed,
}

/// MSI 종료 코드: 성공 0, 다시 시작 필요 3010(`ERROR_SUCCESS_REBOOT_REQUIRED`)·1641(`ERROR_SUCCESS_REBOOT_INITIATED`),
/// 사용자 취소 1602(`ERROR_INSTALL_USEREXIT`). 1618(`ERROR_INSTALL_ALREADY_RUNNING`)은 화면 문구만 다르다.
pub const MSI_REBOOT: [u32; 2] = [3010, 1641];
pub const MSI_USER_EXIT: u32 = 1602;

/// 작업이 끝났을 때의 첫 판정(설계 3.2 표).
pub fn judge(msi: bool, result: &JobResult, seen: &Observation) -> Verdict {
    match *result {
        JobResult::NotStarted { .. } => Verdict::Failed,
        JobResult::ElevationDeclined => Verdict::Cancelled,
        // 끝났는지 모르면 키가 사라져도 확정하지 않는다.
        JobResult::NoHandle | JobResult::WaitFailed => Verdict::NotConfirmed,
        // MSI는 종료 코드가 뜻이 정해져 있으므로 먼저 본다. 성공(0)만 등록·대기 증거와 함께 제거됨이 된다.
        JobResult::Exited { code, children } if msi => match code {
            Some(MSI_USER_EXIT) => Verdict::Cancelled,
            Some(code) if MSI_REBOOT.contains(&code) => Verdict::RebootPending,
            Some(0) => confirmed(children, is_gone(true, seen)),
            None => Verdict::NotConfirmed,
            Some(_) => Verdict::Failed,
        },
        // 일반 실행 파일의 종료 코드는 뜻이 제각각이라 판정에 쓰지 않는다(기록만).
        JobResult::Exited { children, .. } => confirmed(children, is_gone(false, seen)),
    }
}

/// 추적 범위가 모두 끝났고 등록이 사라졌을 때만 제거됨.
fn confirmed(children: Children, gone: bool) -> Verdict {
    if children == Children::Finished && gone {
        Verdict::Removed
    } else {
        Verdict::NotConfirmed
    }
}

/// "다시 확인"(설계 3.2). `notConfirmed`만 다시 보고, 처음 판정에 모자랐던 증거가 지금 채워졌으면 `removed`로 바꾼다.
/// `children_now`는 남겨 둔 작업 개체를 지금 다시 조회한 결과다(처음에 기다리지 않았던 자식이 이제 끝났는지).
///
/// - `cancelled`·`failed`는 키가 나중에 사라져도 바꾸지 않는다(그 사이 다른 경로로 지웠을 수 있다).
/// - 프로세스가 끝난 것을 보지 못한 결과(핸들 없음, 기다리기 실패, MSI 종료 코드 없음)는 올리지 않는다.
///   사용자의 클릭은 프로세스가 끝났다는 증거가 아니다(GPT 교차 검토 반영).
/// - `rebootPending`은 다시 시작이 빠진 증거라 이 세션 안에서는 올리지 않는다.
pub fn recheck(
    previous: Verdict,
    msi: bool,
    result: &JobResult,
    children_now: Children,
    seen: &Observation,
) -> Verdict {
    match previous {
        Verdict::NotConfirmed => match *result {
            JobResult::Exited { code, .. } if !msi || code == Some(0) => {
                confirmed(children_now, is_gone(msi, seen))
            }
            _ => Verdict::NotConfirmed,
        },
        _ => previous,
    }
}

/// 등록이 사라졌는지: 키가 `absent`이고, MSI면 제품도 설치 안 됨.
fn is_gone(msi: bool, seen: &Observation) -> bool {
    seen.registry == RegState::Absent && (!msi || seen.msi == Some(MsiState::NotInstalled))
}

/// 계획의 등록을 다시 본다(설계 3.1). `source`는 계획을 만든 곳이다.
pub fn observe(plan: &Plan, source: &Source, probe: &dyn Probe) -> Observation {
    let registry = match registry::read_key(source, &plan.key_name) {
        KeyRead::Present(values) if *values == plan.values => RegState::Present,
        KeyRead::Present(_) => RegState::Changed,
        KeyRead::Absent => RegState::Absent,
        KeyRead::Unknown => RegState::Unknown,
    };
    let msi = plan
        .msi
        .as_ref()
        .map(|msi| msi_state(msi.context, probe.msi_contexts(&msi.product_code)));
    Observation { registry, msi }
}

fn msi_state(context: MsiContext, answered: Result<Vec<MsiContext>, ()>) -> MsiState {
    match answered {
        Ok(contexts) if contexts.contains(&context) => MsiState::Installed,
        Ok(_) => MsiState::NotInstalled,
        Err(()) => MsiState::Unknown,
    }
}

/// 화면에 보내는 결과.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    pub verdict: Verdict,
    pub result: JobResult,
    pub observation: Observation,
}
