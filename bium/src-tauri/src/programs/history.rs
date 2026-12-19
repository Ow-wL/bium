//! 제거 기록을 **읽기만** 하는 조회(v0.8 설계 R1·R2·R10).
//!
//! v0.7의 `Journal::open`은 폴더와 잠금 파일을 만들고, 끊긴 꼬리를 잘라 내고, `interrupted` 줄을 덧붙인다.
//! 잔여물 탐지는 아무것도 쓰지 않아야 하므로 그 길을 쓰지 않고 여기서 따로 읽는다:
//! - 파일이 없으면 만들지 않고 "없음"을 돌려준다. 잠금 파일은 만들지도 잡지도 않는다.
//! - 다른 비움 창이 쓰는 중이어도 읽을 수 있게 공유 읽기로 열고, 줄바꿈으로 끝난 **완전한 줄만** 해석한다.
//! - 링크를 따라가지 않고 열어, 링크가 하나뿐인 일반 파일일 때만 읽는다.
//!
//! 작업마다 `intent` → `invoked{started:true}` → `observed`가 순서대로 있고 **마지막 판정이 `removed`**인 것만
//! 잔여물을 찾을 수 있다(F-UNI-3). 다시 확인으로 올라간 `removed`도 마지막 판정이면 된다.

use super::View;
use crate::delete::journal::{
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, imp::is_single_plain_file,
};
use serde::Serialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;

use super::journal::LOG_FILE;

const FILE_SHARE_WRITE: u32 = 0x2;
const FILE_SHARE_DELETE: u32 = 0x4;

/// 이보다 큰 기록은 읽지 않는다. 한 줄이 1 KB 안팎이라 제거 수만 번에 해당한다.
const MAX_BYTES: u64 = 64 * 1024 * 1024;

/// 기록 파일 상태. JSON 모양: `"ok"`, `"missing"`, `"unreadable"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum HistoryStatus {
    Ok,
    /// 아직 제거를 한 번도 실행하지 않았다(기록 파일이 없다).
    Missing,
    /// 열지 못했거나, 일반 파일이 아니거나, 너무 크다.
    Unreadable,
}

/// 잔여물을 찾을 수 있는지. JSON 모양: `{ "kind": "ready", "removedTime": 1797623230371 }`
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Eligibility {
    /// 마지막 판정이 `removed`. `removedTime`은 그 판정 줄의 시각(밀리초).
    #[serde(rename_all = "camelCase")]
    Ready { removed_time: u64 },
    /// 마지막 판정이 `removed`가 아니다.
    NotRemoved,
    /// 제거 중 앱이 꺼져 결과를 모른다.
    Interrupted,
    /// 제거 프로그램을 실행하지 않았다(실행 전 확인 실패, UAC 거절 등).
    NotStarted,
    /// 판정 줄이 없다(다른 비움 창이 제거하는 중일 수 있다).
    NoVerdict,
    /// 현재 사용자 등록인데 기록한 사용자(SID)가 지금 사용자와 다르거나 확인하지 못했다.
    OtherUser,
    /// 줄 순서가 어긋났거나 필요한 값이 없다.
    BadRecord,
}

/// 기록의 작업 하나(화면의 "제거 기록" 한 행).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryJob {
    pub job_id: String,
    pub name: Option<String>,
    pub publisher: Option<String>,
    pub view: Option<View>,
    /// `intent` 시각(밀리초).
    pub time: Option<u64>,
    /// 마지막 판정(`removed`, `notConfirmed` 등) 또는 `interrupted`. 없으면 `None`.
    pub verdict: Option<String>,
    pub eligibility: Eligibility,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct History {
    pub status: HistoryStatus,
    /// 최근 작업이 먼저.
    pub jobs: Vec<HistoryJob>,
}

/// 기록 폴더 `dir`의 제거 기록을 읽는다. 아무것도 만들거나 쓰지 않는다.
/// `current_sid`는 지금 사용자 SID(현재 사용자 등록 작업의 사용자 확인, 설계 R10).
pub fn read(dir: &Path, current_sid: Option<&OsStr>) -> History {
    match read_bytes(&dir.join(LOG_FILE)) {
        Ok(Some(bytes)) => History {
            status: HistoryStatus::Ok,
            jobs: parse(&bytes, current_sid),
        },
        Ok(None) => History {
            status: HistoryStatus::Missing,
            jobs: Vec::new(),
        },
        Err(_) => History {
            status: HistoryStatus::Unreadable,
            jobs: Vec::new(),
        },
    }
}

/// 읽기 전용으로 연다. 다른 비움 창이 쓰기 핸들을 쥐고 있어도 열 수 있고, 우리가 연 동안에도 그 창이 열고 쓸 수 있게
/// 쓰기·삭제 공유를 허용한다(우리는 읽기만 한다). 재분석 지점은 따라가지 않는다.
fn open_shared(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

/// 파일이 없으면 `None`. 링크를 따라가지 않고 공유 읽기로 열어, 링크가 하나뿐인 일반 파일만 읽는다.
fn read_bytes(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
        Ok(_) => {}
    }
    let file = open_shared(path)?;
    if !is_single_plain_file(&file)? {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "제거 기록이 링크가 하나뿐인 일반 파일이 아니다",
        ));
    }
    if file.metadata()?.len() > MAX_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "제거 기록이 너무 크다",
        ));
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "제거 기록이 너무 크다",
        ));
    }
    Ok(Some(bytes))
}

/// 작업 하나가 기록에서 어디까지 왔는지. v0.7 쓰는 쪽(`job.rs`)의 순서만 받아들인다:
/// `intent` → `invoked` → 첫 `observed`(`recheck:false`) → 다시 확인 `observed`(`recheck:true`)…,
/// 또는 판정 전에 `interrupted`(그 뒤로는 아무 줄도 오지 않는다).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Intent,
    Invoked,
    Observed,
    Interrupted,
}

/// 작업 하나를 읽는 중의 상태.
struct Draft {
    intent: Value,
    stage: Stage,
    /// `invoked` 줄의 `started`.
    started: Option<bool>,
    /// 마지막 판정(`observed`의 `verdict` 또는 `"interrupted"`)과 그 시각.
    last: Option<(String, u64)>,
    bad: bool,
}

impl Draft {
    /// `phase` 줄 하나를 받는다. 순서가 어긋나거나 필요한 값이 없으면 이 작업을 믿지 않는다.
    fn step(&mut self, phase: &str, value: &Value) {
        if self.bad {
            return;
        }
        let time = value["time"].as_u64();
        let next = match (phase, self.stage) {
            ("invoked", Stage::Intent) => match (value["started"].as_bool(), time) {
                (Some(started), Some(_)) => {
                    self.started = Some(started);
                    Some(Stage::Invoked)
                }
                _ => None,
            },
            // 첫 판정은 `recheck:false`.
            ("observed", Stage::Invoked) => {
                match (value["verdict"].as_str(), time, value["recheck"].as_bool()) {
                    (Some(verdict), Some(time), Some(false)) => {
                        self.last = Some((verdict.to_string(), time));
                        Some(Stage::Observed)
                    }
                    _ => None,
                }
            }
            // 다시 확인(`recheck:true`). 쓰는 쪽(`outcome::recheck`)은 `notConfirmed`만 `removed`로 올리고,
            // 다른 판정은 그대로 둔다. 그 밖의 바뀜은 v0.7이 쓸 수 없는 기록이다.
            // 같은 판정이 이어지면 처음 그 판정이 된 시각을 유지한다(`removed`가 언제부터인지가 뒤 단계 근거다).
            ("observed", Stage::Observed) => {
                match (
                    value["verdict"].as_str(),
                    time,
                    value["recheck"].as_bool(),
                    &self.last,
                ) {
                    (Some(verdict), Some(time), Some(true), Some((previous, _)))
                        if previous == "notConfirmed" && verdict == "removed" =>
                    {
                        self.last = Some((verdict.to_string(), time));
                        Some(Stage::Observed)
                    }
                    (Some(verdict), Some(_), Some(true), Some((previous, _)))
                        if previous == verdict =>
                    {
                        Some(Stage::Observed)
                    }
                    _ => None,
                }
            }
            // 판정 없이 끝난 작업에만 붙는다(호출 전이면 `invoked`가 없다).
            ("interrupted", Stage::Intent | Stage::Invoked) => time.map(|time| {
                self.last = Some(("interrupted".to_string(), time));
                Stage::Interrupted
            }),
            _ => None,
        };
        match next {
            Some(stage) => self.stage = stage,
            None => self.bad = true,
        }
    }
}

/// 기록 바이트에서 작업 목록을 만든다(최근이 먼저). 줄바꿈으로 끝나지 않은 마지막 조각은 버린다.
///
/// 해석하지 못하는 온전한 줄은 어느 작업의 줄인지 알 수 없으므로, 그때 아직 끝나지 않은(이후 줄을 받을 수 있는)
/// 작업을 모두 믿지 않는다. `intent`보다 먼저 나온 같은 작업의 줄이 있으면 그 작업도 믿지 않는다.
pub fn parse(bytes: &[u8], current_sid: Option<&OsStr>) -> Vec<HistoryJob> {
    let complete = match bytes.iter().rposition(|&b| b == b'\n') {
        Some(i) => &bytes[..=i],
        None => &[][..],
    };
    let mut order: Vec<String> = Vec::new();
    let mut drafts: HashMap<String, Draft> = HashMap::new();
    let mut early: HashSet<String> = HashSet::new();
    for raw in complete.split(|&b| b == b'\n') {
        if raw.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        // 작업이 없는 줄은 쓰는 쪽의 `repaired`뿐이다. 그 밖에 `phase`나 `job`을 읽지 못하면 어느 작업의 줄인지 모른다.
        let parsed = serde_json::from_slice::<Value>(raw).ok().and_then(|value| {
            let phase = value["phase"].as_str()?.to_string();
            let job = match value["job"].as_str() {
                Some(job) => Some(job.to_string()),
                None if phase == "repaired" => None,
                None => return None,
            };
            Some((phase, job, value))
        });
        let Some((phase, job, value)) = parsed else {
            for draft in drafts.values_mut() {
                if draft.stage != Stage::Interrupted {
                    draft.bad = true;
                }
            }
            continue;
        };
        let Some(job) = job else {
            continue;
        };
        if phase == "intent" {
            match drafts.get_mut(&job) {
                // 같은 작업의 `intent`가 두 번이면 어느 쪽을 믿을지 모른다.
                Some(draft) => draft.bad = true,
                None => {
                    let ok = value["time"].as_u64().is_some()
                        && serde_json::from_value::<View>(value["view"].clone()).is_ok()
                        && !early.contains(&job);
                    order.push(job.clone());
                    drafts.insert(
                        job,
                        Draft {
                            intent: value,
                            stage: Stage::Intent,
                            started: None,
                            last: None,
                            bad: !ok,
                        },
                    );
                }
            }
            continue;
        }
        match drafts.get_mut(&job) {
            Some(draft) => draft.step(&phase, &value),
            None => {
                early.insert(job);
            }
        }
    }
    order
        .into_iter()
        .rev()
        .filter_map(|id| {
            let draft = drafts.remove(&id)?;
            Some(finish(id, draft, current_sid))
        })
        .collect()
}

fn finish(job_id: String, draft: Draft, current_sid: Option<&OsStr>) -> HistoryJob {
    let intent = &draft.intent;
    let text = |v: &Value| v.as_str().map(str::to_string);
    let view = serde_json::from_value::<View>(intent["view"].clone()).ok();
    let eligibility = if draft.bad || view.is_none() {
        Eligibility::BadRecord
    } else {
        match &draft.last {
            None => Eligibility::NoVerdict,
            Some((verdict, _)) if verdict == "interrupted" => Eligibility::Interrupted,
            Some(_) if draft.started != Some(true) => Eligibility::NotStarted,
            Some((verdict, _)) if verdict != "removed" => Eligibility::NotRemoved,
            Some((_, time)) => {
                let same_user = view != Some(View::Hkcu)
                    || matches!(
                        (intent["sid"].as_str(), current_sid.and_then(OsStr::to_str)),
                        (Some(recorded), Some(now)) if recorded.eq_ignore_ascii_case(now)
                    );
                if same_user {
                    Eligibility::Ready {
                        removed_time: *time,
                    }
                } else {
                    Eligibility::OtherUser
                }
            }
        }
    };
    HistoryJob {
        job_id,
        name: text(&intent["values"]["displayName"]),
        publisher: text(&intent["values"]["publisher"]),
        view,
        time: intent["time"].as_u64(),
        verdict: draft.last.map(|(verdict, _)| verdict),
        eligibility,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::ffi::OsString;

    const SID: &str = "S-1-5-21-1-2-3-1001";

    fn line(value: Value) -> String {
        format!("{value}\n")
    }

    fn intent(job: &str, view: &str, sid: Option<&str>) -> String {
        line(json!({
            "phase": "intent", "job": job, "time": 10, "view": view, "sid": sid,
            "values": { "displayName": format!("앱 {job}"), "publisher": "게시자" },
        }))
    }

    fn invoked(job: &str, started: bool) -> String {
        line(json!({ "phase": "invoked", "job": job, "time": 11, "started": started }))
    }

    fn observed(job: &str, verdict: &str, time: u64) -> String {
        line(
            json!({ "phase": "observed", "job": job, "time": time, "verdict": verdict, "recheck": false }),
        )
    }

    fn rechecked(job: &str, verdict: &str, time: u64) -> String {
        line(
            json!({ "phase": "observed", "job": job, "time": time, "verdict": verdict, "recheck": true }),
        )
    }

    fn interrupted(job: &str) -> String {
        line(json!({ "phase": "interrupted", "job": job, "time": 30, "invokedStarted": true }))
    }

    fn parse_text(text: &str) -> Vec<HistoryJob> {
        let sid = OsString::from(SID);
        parse(text.as_bytes(), Some(sid.as_os_str()))
    }

    fn only(text: &str) -> Eligibility {
        let jobs = parse_text(text);
        assert_eq!(jobs.len(), 1, "{jobs:?}");
        jobs[0].eligibility.clone()
    }

    #[test]
    fn only_a_started_job_whose_last_verdict_is_removed_is_ready() {
        let ok = intent("a", "hklm64", None) + &invoked("a", true) + &observed("a", "removed", 20);
        assert_eq!(only(&ok), Eligibility::Ready { removed_time: 20 });
        // 다시 확인으로 올라간 `removed`도 마지막이면 된다.
        let rechecked = intent("a", "hklm32", None)
            + &invoked("a", true)
            + &observed("a", "notConfirmed", 20)
            + &rechecked("a", "removed", 25);
        assert_eq!(only(&rechecked), Eligibility::Ready { removed_time: 25 });
        for verdict in ["notConfirmed", "rebootPending", "cancelled", "failed"] {
            let text =
                intent("a", "hklm64", None) + &invoked("a", true) + &observed("a", verdict, 20);
            assert_eq!(only(&text), Eligibility::NotRemoved, "{verdict}");
        }
    }

    #[test]
    fn interrupted_unfinished_and_not_started_jobs_are_not_ready() {
        let cut = intent("a", "hkcu", Some(SID)) + &invoked("a", true) + &interrupted("a");
        assert_eq!(only(&cut), Eligibility::Interrupted);
        let running = intent("a", "hklm64", None) + &invoked("a", true);
        assert_eq!(only(&running), Eligibility::NoVerdict);
        let declined =
            intent("a", "hklm64", None) + &invoked("a", false) + &observed("a", "cancelled", 20);
        assert_eq!(only(&declined), Eligibility::NotStarted);
        // 실행하지 않은 작업이 (잘못) `removed`로 적혀 있어도 찾지 않는다.
        let odd =
            intent("a", "hklm64", None) + &invoked("a", false) + &observed("a", "removed", 20);
        assert_eq!(only(&odd), Eligibility::NotStarted);
    }

    #[test]
    fn records_out_of_order_or_incomplete_are_bad() {
        // `invoked` 없이 판정(기록 쓰기가 실패한 경우): 실행했다는 증거가 없다.
        let no_invoked = intent("a", "hklm64", None) + &observed("a", "removed", 20);
        assert_eq!(only(&no_invoked), Eligibility::BadRecord);
        let twice = intent("a", "hklm64", None)
            + &invoked("a", true)
            + &invoked("a", true)
            + &observed("a", "removed", 20);
        assert_eq!(only(&twice), Eligibility::BadRecord);
        let late = intent("a", "hklm64", None)
            + &invoked("a", true)
            + &observed("a", "removed", 20)
            + &invoked("a", true);
        assert_eq!(only(&late), Eligibility::BadRecord);
        let two_intents = intent("a", "hklm64", None)
            + &intent("a", "hklm64", None)
            + &invoked("a", true)
            + &observed("a", "removed", 20);
        assert_eq!(only(&two_intents), Eligibility::BadRecord);
        let no_view = line(json!({ "phase": "intent", "job": "a", "time": 1, "values": {} }))
            + &invoked("a", true)
            + &observed("a", "removed", 20);
        assert_eq!(only(&no_view), Eligibility::BadRecord);
        let no_time = intent("a", "hklm64", None)
            + &invoked("a", true)
            + &line(json!({ "phase": "observed", "job": "a", "verdict": "removed" }));
        assert_eq!(only(&no_time), Eligibility::BadRecord);
    }

    #[test]
    fn current_user_jobs_need_the_same_sid() {
        let mine =
            intent("a", "hkcu", Some(SID)) + &invoked("a", true) + &observed("a", "removed", 20);
        assert_eq!(only(&mine), Eligibility::Ready { removed_time: 20 });
        let other = intent("a", "hkcu", Some("S-1-5-21-9-9-9-1002"))
            + &invoked("a", true)
            + &observed("a", "removed", 20);
        assert_eq!(only(&other), Eligibility::OtherUser);
        let none = intent("a", "hkcu", None) + &invoked("a", true) + &observed("a", "removed", 20);
        assert_eq!(only(&none), Eligibility::OtherUser);
        // 지금 사용자를 확인하지 못해도 찾지 않는다.
        assert_eq!(
            parse(mine.as_bytes(), None)[0].eligibility,
            Eligibility::OtherUser
        );
    }

    #[test]
    fn newest_first_with_display_values_and_cut_tail_ignored() {
        let text = intent("a", "hklm64", None)
            + &invoked("a", true)
            + &observed("a", "removed", 20)
            + &intent("b", "hkcu", Some(SID))
            + "{\"phase\":\"invoked\",\"job\":\"b\"";
        let jobs = parse_text(&text);
        assert_eq!(jobs.len(), 2);
        assert_eq!(jobs[0].job_id, "b");
        assert_eq!(jobs[0].eligibility, Eligibility::NoVerdict);
        assert_eq!(jobs[1].name.as_deref(), Some("앱 a"));
        assert_eq!(jobs[1].publisher.as_deref(), Some("게시자"));
        assert_eq!(jobs[1].view, Some(View::Hklm64));
        assert_eq!(jobs[1].time, Some(10));
        assert_eq!(jobs[1].verdict.as_deref(), Some("removed"));
        // 해석하지 못하는 줄, 모르는 작업의 줄은 건너뛴다.
        let noisy = "not json\n".to_string() + &observed("zz", "removed", 1) + &text;
        assert_eq!(parse_text(&noisy).len(), 2);
    }

    #[test]
    fn nothing_after_interrupted_or_before_intent_counts() {
        // 중단으로 닫힌 작업 뒤의 판정은 받지 않는다.
        let after_cut = intent("a", "hklm64", None)
            + &invoked("a", true)
            + &interrupted("a")
            + &observed("a", "removed", 40);
        assert_eq!(only(&after_cut), Eligibility::BadRecord);
        // 판정 뒤에 `interrupted`가 오는 일은 없다.
        let cut_after = intent("a", "hklm64", None)
            + &invoked("a", true)
            + &observed("a", "removed", 20)
            + &interrupted("a");
        assert_eq!(only(&cut_after), Eligibility::BadRecord);
        // `intent`보다 먼저 같은 작업의 줄이 있었다.
        let early = observed("a", "notConfirmed", 5)
            + &intent("a", "hklm64", None)
            + &invoked("a", true)
            + &observed("a", "removed", 20);
        assert_eq!(only(&early), Eligibility::BadRecord);
    }

    #[test]
    fn verdict_lines_must_follow_the_writer_order() {
        // 첫 판정이 두 번(다시 확인 표시 없음).
        let two_first = intent("a", "hklm64", None)
            + &invoked("a", true)
            + &observed("a", "notConfirmed", 20)
            + &observed("a", "removed", 25);
        assert_eq!(only(&two_first), Eligibility::BadRecord);
        // 첫 판정이 다시 확인으로 적혀 있다.
        let recheck_first =
            intent("a", "hklm64", None) + &invoked("a", true) + &rechecked("a", "removed", 20);
        assert_eq!(only(&recheck_first), Eligibility::BadRecord);
        // `removed` 뒤의 불완전한 판정 줄(판정 값 없음)도 그 작업을 믿지 않게 한다.
        let torn = intent("a", "hklm64", None)
            + &invoked("a", true)
            + &observed("a", "removed", 20)
            + &line(json!({ "phase": "observed", "job": "a", "time": 30, "recheck": true }));
        assert_eq!(only(&torn), Eligibility::BadRecord);
        // 시각이 없는 `intent`·`invoked`.
        let no_intent_time =
            line(json!({ "phase": "intent", "job": "a", "view": "hklm64", "values": {} }))
                + &invoked("a", true)
                + &observed("a", "removed", 20);
        assert_eq!(only(&no_intent_time), Eligibility::BadRecord);
        let no_invoked_time = intent("a", "hklm64", None)
            + &line(json!({ "phase": "invoked", "job": "a", "started": true }))
            + &observed("a", "removed", 20);
        assert_eq!(only(&no_invoked_time), Eligibility::BadRecord);
        // 다시 확인은 `notConfirmed` → `removed`만 바꾼다. `removed`를 되돌리거나 실패·취소를 올리는 줄은 쓰일 수 없다.
        for (first, again) in [
            ("removed", "notConfirmed"),
            ("failed", "removed"),
            ("cancelled", "removed"),
            ("rebootPending", "removed"),
        ] {
            let text = intent("a", "hklm64", None)
                + &invoked("a", true)
                + &observed("a", first, 20)
                + &rechecked("a", again, 30);
            assert_eq!(only(&text), Eligibility::BadRecord, "{first} → {again}");
        }
        // 같은 판정을 다시 적으면 처음 시각을 유지한다.
        let same = intent("a", "hklm64", None)
            + &invoked("a", true)
            + &observed("a", "notConfirmed", 20)
            + &rechecked("a", "notConfirmed", 25)
            + &rechecked("a", "removed", 30)
            + &rechecked("a", "removed", 40);
        assert_eq!(only(&same), Eligibility::Ready { removed_time: 30 });
    }

    #[test]
    fn interleaved_jobs_keep_their_own_lines() {
        let text = intent("a", "hklm64", None)
            + &intent("b", "hklm32", None)
            + &invoked("b", true)
            + &invoked("a", true)
            + &observed("b", "cancelled", 21)
            + &observed("a", "removed", 22);
        let jobs = parse_text(&text);
        assert_eq!(jobs[0].job_id, "b");
        assert_eq!(jobs[0].eligibility, Eligibility::NotRemoved);
        assert_eq!(jobs[1].eligibility, Eligibility::Ready { removed_time: 22 });
    }

    #[test]
    fn an_unreadable_line_distrusts_jobs_that_were_still_open() {
        // 해석하지 못한 줄이 어느 작업의 것인지 모르므로, 그때 이후 줄을 받을 수 있던 작업은 믿지 않는다.
        let text = intent("a", "hklm64", None)
            + &invoked("a", true)
            + &observed("a", "removed", 20)
            + &intent("b", "hkcu", Some(SID))
            + &invoked("b", true)
            + &interrupted("b")
            + "{\"phase\": 깨진 줄\n"
            + &intent("c", "hklm64", None)
            + &invoked("c", true)
            + &observed("c", "removed", 40);
        let jobs = parse_text(&text);
        assert_eq!(jobs[0].eligibility, Eligibility::Ready { removed_time: 40 });
        assert_eq!(jobs[1].eligibility, Eligibility::Interrupted);
        assert_eq!(jobs[2].eligibility, Eligibility::BadRecord);
        // `job`이 없거나 문자열이 아닌 작업 줄도 어느 작업 것인지 모르는 줄이다(`repaired`만 예외).
        for broken in [
            json!({ "phase": "observed", "time": 30, "verdict": "notConfirmed", "recheck": true }),
            json!({ "phase": "observed", "job": 7, "time": 30, "verdict": "notConfirmed", "recheck": true }),
        ] {
            let text = intent("a", "hklm64", None)
                + &invoked("a", true)
                + &observed("a", "removed", 20)
                + &line(broken);
            assert_eq!(only(&text), Eligibility::BadRecord);
        }
        let repaired = intent("a", "hklm64", None)
            + &invoked("a", true)
            + &observed("a", "removed", 20)
            + &line(json!({ "phase": "repaired", "time": 30, "removedBytes": 5 }));
        assert_eq!(only(&repaired), Eligibility::Ready { removed_time: 20 });
        // 줄바꿈이 없는 마지막 조각은 문법이 맞아도 아직 쓰는 중으로 보고 무시한다.
        let tail = intent("a", "hklm64", None)
            + &invoked("a", true)
            + observed("a", "removed", 20).trim_end();
        assert_eq!(only(&tail), Eligibility::NoVerdict);
    }

    #[test]
    fn the_writer_can_open_and_append_while_we_hold_the_log() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join(LOG_FILE);
        std::fs::write(&log, intent("a", "hklm64", None)).unwrap();
        // 조회가 쓰는 열기 함수 그대로 핸들을 쥐고 있는다.
        let _reader = open_shared(&log).unwrap();
        let mut unknown = |_: &Value| "unknown";
        let (mut journal, _) =
            super::super::journal::Journal::open(dir.path(), &mut unknown).unwrap();
        // 열 때 판정 없는 "a"에 `interrupted`가 붙고, 새 작업 "b"는 쓰는 쪽 순서 그대로 적힌다.
        journal.intent("b", json!({ "view": "hklm64" })).unwrap();
        journal.invoked("b", true, json!({})).unwrap();
        journal
            .observed("b", json!({ "verdict": "removed", "recheck": false }))
            .unwrap();
        drop(journal);
        let jobs = read(dir.path(), None).jobs;
        assert_eq!(jobs[0].job_id, "b");
        assert!(matches!(jobs[0].eligibility, Eligibility::Ready { .. }));
        assert_eq!(jobs[1].eligibility, Eligibility::Interrupted);
    }

    #[test]
    fn serializes_for_the_screen() {
        let text =
            intent("a", "hklm64", None) + &invoked("a", true) + &observed("a", "removed", 20);
        let value = serde_json::to_value(History {
            status: HistoryStatus::Ok,
            jobs: parse_text(&text),
        })
        .unwrap();
        assert_eq!(value["status"], "ok");
        assert_eq!(value["jobs"][0]["jobId"], "a");
        assert_eq!(value["jobs"][0]["view"], "hklm64");
        assert_eq!(
            value["jobs"][0]["eligibility"],
            json!({ "kind": "ready", "removedTime": 20 })
        );
    }

    #[test]
    fn reading_creates_and_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("없는 폴더");
        assert_eq!(read(&missing, None).status, HistoryStatus::Missing);
        assert!(!missing.exists(), "폴더를 만들면 안 된다");
        assert_eq!(read(dir.path(), None).status, HistoryStatus::Missing);

        let text = intent("a", "hklm64", None)
            + &invoked("a", true)
            + &observed("a", "removed", 20)
            + "{\"pha";
        let log = dir.path().join(LOG_FILE);
        std::fs::write(&log, &text).unwrap();
        let before = std::fs::metadata(&log).unwrap().modified().unwrap();
        let history = read(dir.path(), None);
        assert_eq!(history.status, HistoryStatus::Ok);
        assert_eq!(history.jobs.len(), 1);
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            text,
            "끊긴 꼬리를 잘라 내면 안 된다"
        );
        assert_eq!(std::fs::metadata(&log).unwrap().modified().unwrap(), before);
        assert!(
            !dir.path().join(super::super::journal::LOCK_FILE).exists(),
            "잠금 파일을 만들면 안 된다"
        );
    }

    #[test]
    fn reads_while_the_writer_holds_the_log() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join(LOG_FILE);
        let text =
            intent("a", "hklm64", None) + &invoked("a", true) + &observed("a", "removed", 20);
        std::fs::write(&log, &text).unwrap();
        // v0.7 기록 쓰기와 같은 공유 모드로 쥐고 있어도 읽는다.
        let _writer = OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&log)
            .unwrap();
        assert_eq!(read(dir.path(), None).jobs.len(), 1);
    }

    #[test]
    fn a_log_that_is_not_one_plain_file_is_unreadable() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(LOG_FILE)).unwrap();
        assert_eq!(read(dir.path(), None).status, HistoryStatus::Unreadable);

        let dir = tempfile::tempdir().unwrap();
        let other = dir.path().join("other.jsonl");
        std::fs::write(&other, "").unwrap();
        std::fs::hard_link(&other, dir.path().join(LOG_FILE)).unwrap();
        assert_eq!(read(dir.path(), None).status, HistoryStatus::Unreadable);
    }
}
