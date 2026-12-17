//! 제거 작업 하나(v0.7 설계 2.3, 3장, 4장). 순서:
//!
//! 1. `begin`: 비움이 관리자 권한이 아닌지 보고, 실행 슬롯을 잡으면서 보관한 계획을 토큰으로 한 번만 꺼낸다.
//! 2. `prepare`: 기록을 열고(잠금, 중단된 작업 복구), 키를 다시 읽어 계획을 다시 만들어 **보관한 계획과 전부 같은지**
//!    비교한 뒤, `intent`를 써서 디스크까지 내린다. 하나라도 실패하면 실행하지 않는다.
//! 3. `run`(작업 전용 스레드): 실행 준비(작업 개체·COM) → 실행 파일을 **열어 쥔 채** 계획 때와 같은지 확인 → 실행
//!    (`invoked`) → 쥔 파일을 놓음 → 끝날 때까지 대기 → 등록을 다시 보고 판정(`observed`). 슬롯은 이때 놓는다.
//!
//! 마지막 작업은 "다시 확인"을 위해 서비스에 남는다(작업 개체도 함께: 기다리지 않았던 자식이 끝났는지 다시 본다).

use super::journal::{self, Journal};
use super::launch::{self, Tracker};
use super::outcome::{self, Children, JobResult, Observation, Outcome, Verdict};
use super::plan::{self, Plan, Probe};
use super::registry::{self, KeyRead, Source};
use super::{ProgramService, RawEntry, Slot, View};
use crate::delete::fileinfo::{self, OpenError};
use crate::delete::journal::{JobId, file_id_text};
use crate::delete::policy::{self, RealDir};
use serde::Serialize;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;

/// 실행을 시작하지 못한 이유. JSON 모양: `{ "kind": "stale" }`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RunError {
    /// 토큰이 맞지 않거나(이미 썼거나, 목록을 새로 불러왔거나, 다른 창), 확인 창 뒤 등록·실행 파일이 바뀌었다.
    Stale,
    /// 다른 제거·다시 확인이 진행 중이거나 업데이트를 설치하는 중이다.
    Busy,
    /// 다른 비움 창이 제거 기록을 쥐고 있다(그 창에서 제거 중).
    JournalBusy,
    /// 비움이 관리자 권한으로 실행 중이다.
    Elevated,
    /// 기록을 열거나 쓰지 못했다(실행하지 않았다). 다시 확인에서는: 그 작업의 기록이 온전하지 않아 다시 확인하지 않는다.
    Failed,
}

/// 진행 알림(설계 5장). 화면은 다른 작업 ID의 알림을 버린다.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum UninstallEvent {
    /// 제거 프로그램을 실행했다.
    Started { job: String },
    /// 첫 프로세스는 끝났지만 그 프로세스가 띄운 프로세스가 남아 있다. 화면은 "기다리지 않고 확인"을 보인다.
    ChildrenRunning { job: String },
    /// 판정을 기록했다. `logFailed`: 실행 뒤 기록(`invoked`·`observed`)을 디스크에 쓰지 못했다. 화면은 경고하고,
    /// 다음 시작 때 이 작업은 "중단됨"으로 남을 수 있다.
    #[serde(rename_all = "camelCase")]
    Done {
        job: String,
        outcome: Outcome,
        log_failed: bool,
    },
}

/// 쥔 실행 슬롯. 버리면 놓는다(어느 길로 끝나든, 같은 값일 때만).
struct SlotGuard {
    service: Arc<ProgramService>,
    held: Slot,
}

impl SlotGuard {
    /// 슬롯이 비어 있을 때만 잡는다.
    fn claim(service: &Arc<ProgramService>, held: Slot) -> Result<SlotGuard, RunError> {
        let mut slot = service.slot.lock().unwrap_or_else(|e| e.into_inner());
        if *slot != Slot::Free {
            return Err(RunError::Busy);
        }
        *slot = held.clone();
        Ok(SlotGuard {
            service: Arc::clone(service),
            held,
        })
    }
}

impl Drop for SlotGuard {
    fn drop(&mut self) {
        let mut slot = self.service.slot.lock().unwrap_or_else(|e| e.into_inner());
        if *slot == self.held {
            *slot = Slot::Free;
        }
    }
}

/// 슬롯을 쥔 작업. 버리면 슬롯을 놓는다.
pub struct Ticket {
    slot: SlotGuard,
    pub job: String,
    pub plan: Plan,
    pub source: Source,
}

/// 다시 확인할 수 있게 남겨 두는 마지막 작업.
#[derive(Debug, Clone)]
pub struct LastJob {
    pub job: String,
    pub plan: Plan,
    pub source: Source,
    pub result: JobResult,
    pub verdict: Verdict,
    /// 기다리지 못한 자식을 다시 볼 작업 개체(현재 사용자 실행만).
    pub tracker: Option<Arc<Tracker>>,
    /// 실행 뒤 기록을 쓰지 못했다. 기록이 온전하지 않으므로 다시 확인하지 않는다.
    pub log_failed: bool,
}

/// 1단계: 슬롯을 잡고 계획을 꺼낸다. 실패하면 슬롯을 놓는다.
pub fn begin(
    service: &Arc<ProgramService>,
    token: &str,
    window: &str,
    elevated: bool,
) -> Result<Ticket, RunError> {
    if elevated {
        return Err(RunError::Elevated);
    }
    let job = JobId::new()
        .map_err(|_| RunError::Failed)?
        .as_str()
        .to_string();
    let slot = SlotGuard::claim(service, Slot::Job(job.clone()))?;
    service.stop.store(false, Ordering::SeqCst);
    service.close_warned.store(false, Ordering::SeqCst);
    let plan = service.take_plan(token, window).ok_or(RunError::Stale)?;
    let source = service.source(plan.view).ok_or(RunError::Stale)?;
    Ok(Ticket {
        slot,
        job,
        plan,
        source,
    })
}

/// 2단계: 기록을 열고, 계획을 다시 만들어 비교하고, `intent`를 쓴다. 돌려준 수는 이번에 `interrupted`를 붙인 지난 작업 수.
pub fn prepare(
    ticket: &Ticket,
    dir: &Path,
    probe: &dyn Probe,
    self_dir: Option<&Path>,
    sources: &[Source],
) -> Result<Journal, RunError> {
    let mut journal = open_journal(&ticket.slot.service, dir, sources)?;
    let plan = &ticket.plan;
    let KeyRead::Present(values) = registry::read_key(&ticket.source, &plan.key_name) else {
        return Err(RunError::Stale);
    };
    let entry = RawEntry {
        view: plan.view,
        key_name: plan.key_name.clone(),
        values: *values,
    };
    if super::block_of(&entry, self_dir).is_some() {
        return Err(RunError::Stale);
    }
    match plan::build(&entry, probe) {
        Ok(again) if again == *plan => {}
        _ => return Err(RunError::Stale),
    }
    journal
        .intent(&ticket.job, intent_details(plan, dir))
        .map_err(|_| RunError::Failed)?;
    Ok(journal)
}

/// 기록을 연다. 중단된 작업의 등록은 그 작업의 뷰·키 이름으로 다시 본다(기록만, 판정은 올리지 않는다).
/// HKCU 등록은 기록된 SID가 지금 사용자와 같을 때만 본다(다른 사용자의 기록이면 `unknown`).
pub fn open_journal(
    service: &ProgramService,
    dir: &Path,
    sources: &[Source],
) -> Result<Journal, RunError> {
    let me = crate::delete::sync::current_sid().map(|sid| sid.to_string_lossy().into_owned());
    let mut observe = |intent: &Value| -> &'static str {
        let view = serde_json::from_value::<View>(intent["view"].clone()).ok();
        if view == Some(View::Hkcu) && (me.is_none() || intent["sid"].as_str() != me.as_deref()) {
            return "unknown";
        }
        let key = intent["keyName"].as_str();
        let source = view.and_then(|v| sources.iter().find(|s| s.view == v));
        match (source, key) {
            (Some(source), Some(key)) => match registry::read_key(source, key.as_ref()) {
                KeyRead::Present(_) => "present",
                KeyRead::Absent => "absent",
                KeyRead::Unknown => "unknown",
            },
            _ => "unknown",
        }
    };
    match Journal::open(dir, &mut observe) {
        Ok((journal, recovered)) => {
            service.add_recovered(recovered);
            Ok(journal)
        }
        Err(journal::OpenError::Busy) => Err(RunError::JournalBusy),
        Err(journal::OpenError::Io { recovered }) => {
            service.add_recovered(recovered);
            Err(RunError::Failed)
        }
    }
}

/// 3단계(작업 전용 스레드): 준비 → 쥐고 확인 → 실행 → 대기 → 관찰 → 판정 → 기록. 끝나면 슬롯을 놓는다.
pub fn run(
    ticket: Ticket,
    mut journal: Journal,
    probe: &dyn Probe,
    mut on_event: impl FnMut(UninstallEvent),
) -> Outcome {
    let plan = &ticket.plan;
    let job = ticket.job.clone();
    let mut log_ok = true;
    let not_started = |journal: &mut Journal, result: JobResult| {
        journal
            .invoked(&job, false, json!({ "result": result }))
            .is_ok()
    };
    let (result, tracker) = match launch::ready(plan) {
        Err(result) => {
            log_ok &= not_started(&mut journal, result);
            (result, None)
        }
        // 설계 2.3-3: 확인 창 뒤 실행 파일이 바뀌지 않았는지 호출 바로 앞에서, 파일을 쥔 채 다시 본다.
        Ok(ready) => match plan::hold_exe(&plan.exe, &plan.exe_facts) {
            Err(reason) => {
                let result = JobResult::NotStarted { reason, code: None };
                log_ok &= not_started(&mut journal, result);
                (result, None)
            }
            Ok(held) => {
                let started = ready.start(plan);
                drop(held);
                match started {
                    Err(result) => {
                        log_ok &= not_started(&mut journal, result);
                        (result, None)
                    }
                    Ok(launched) => {
                        let details = json!({
                            "pid": launched.pid,
                            "tracksChildren": launched.tracks_children,
                        });
                        log_ok &= journal.invoked(&job, true, details).is_ok();
                        on_event(UninstallEvent::Started { job: job.clone() });
                        let stop = &ticket.slot.service.stop;
                        launch::wait(launched, stop, || {
                            on_event(UninstallEvent::ChildrenRunning { job: job.clone() })
                        })
                    }
                }
            }
        },
    };
    let seen = outcome::observe(plan, &ticket.source, probe);
    let verdict = outcome::judge(plan.msi.is_some(), &result, &seen);
    log_ok &= journal
        .observed(&job, observed_details(&result, &seen, verdict, false))
        .is_ok();
    drop(journal);
    *ticket
        .slot
        .service
        .last
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(LastJob {
        job: job.clone(),
        plan: plan.clone(),
        source: ticket.source.clone(),
        result,
        verdict,
        tracker: tracker.map(Arc::new),
        log_failed: !log_ok,
    });
    let outcome = Outcome {
        verdict,
        result,
        observation: seen,
    };
    // 화면에 끝을 알리기 전에 슬롯을 놓는다(결과 창에서 바로 "다시 확인"할 수 있게).
    drop(ticket);
    on_event(UninstallEvent::Done {
        job,
        outcome,
        log_failed: !log_ok,
    });
    outcome
}

/// "다시 확인"(설계 3.2). 마지막 작업만, 슬롯을 잡고(다른 제거·업데이트와 겹치지 않게) 관찰부터 기록까지 한다.
/// 관찰할 때마다 `observed`를 한 줄 쓴다. 실행 뒤 기록을 쓰지 못한 작업은 다시 확인하지 않는다.
pub fn recheck(
    service: &Arc<ProgramService>,
    job: &str,
    dir: &Path,
    probe: &dyn Probe,
    sources: &[Source],
) -> Result<Outcome, RunError> {
    let _slot = SlotGuard::claim(service, Slot::Recheck(job.to_string()))?;
    let Some(last) = service
        .last
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .filter(|last| last.job == job)
    else {
        return Err(RunError::Stale);
    };
    if last.log_failed {
        return Err(RunError::Failed);
    }
    let mut journal = open_journal(service, dir, sources)?;
    let children_now = match (&last.result, &last.tracker) {
        (JobResult::Exited { children, .. }, Some(tracker)) if *children != Children::Finished => {
            tracker.children()
        }
        (JobResult::Exited { children, .. }, _) => *children,
        _ => Children::Unknown,
    };
    let seen = outcome::observe(&last.plan, &last.source, probe);
    let verdict = outcome::recheck(
        last.verdict,
        last.plan.msi.is_some(),
        &last.result,
        children_now,
        &seen,
    );
    let mut details = observed_details(&last.result, &seen, verdict, true);
    details["childrenNow"] = json!(children_now);
    journal
        .observed(job, details)
        .map_err(|_| RunError::Failed)?;
    // 처음 작업 결과는 기록의 첫 `observed`에 그대로 있다. 화면과 다음 다시 확인은 지금 본 자식 상태를 쓴다.
    let result = match last.result {
        JobResult::Exited { code, .. } => JobResult::Exited {
            code,
            children: children_now,
        },
        other => other,
    };
    if let Some(stored) = service
        .last
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
        .filter(|stored| stored.job == job)
    {
        stored.verdict = verdict;
        stored.result = result;
    }
    Ok(Outcome {
        verdict,
        result,
        observation: seen,
    })
}

fn observed_details(
    result: &JobResult,
    seen: &Observation,
    verdict: Verdict,
    recheck: bool,
) -> Value {
    json!({
        "result": result,
        "registry": seen.registry,
        "msi": seen.msi,
        "verdict": verdict,
        "recheck": recheck,
    })
}

fn lossy(value: &Option<std::ffi::OsString>) -> Value {
    value
        .as_deref()
        .map_or(Value::Null, |v| json!(v.to_string_lossy()))
}

/// `intent` 줄의 내용(설계 4장). 등록 값의 원래 문자열과 실행할 것, 설치 폴더 증거.
fn intent_details(plan: &Plan, app_dir: &Path) -> Value {
    let values = &plan.values;
    json!({
        "view": plan.view,
        "keyName": plan.key_name.to_string_lossy(),
        "sid": lossy(&plan.sid),
        "values": {
            "displayName": lossy(&values.display_name),
            "publisher": lossy(&values.publisher),
            "displayVersion": lossy(&values.display_version),
            "installDate": lossy(&values.install_date),
            "estimatedSize": values.estimated_size,
            "installLocation": lossy(&values.install_location),
            "uninstallString": lossy(&values.uninstall_string),
            "windowsInstaller": values.windows_installer,
        },
        "launch": plan.launch,
        "exe": plan.exe.to_string_lossy(),
        "exeFileId": file_id_text(plan.exe_facts.id),
        "exeSize": plan.exe_facts.size,
        "exeChangeTime": plan.exe_facts.change_time,
        "args": plan.args,
        "msi": plan.msi.as_ref().map(|m| json!({
            "productCode": m.product_code,
            "context": m.context,
        })),
        "installFolder": install_evidence(plan, app_dir),
    })
}

/// 설치 폴더 증거(설계 4장). v0.9가 나중에 "그 폴더가 지금도 같은 폴더인지" 대조하는 데 쓴다. 확인하지 못하면
/// 그 이유를 그대로 남긴다(그러면 v0.9는 설치 폴더 예외를 주지 않는다).
fn install_evidence(plan: &Plan, app_dir: &Path) -> Value {
    let Some(path) = plan
        .values
        .install_location
        .as_deref()
        .and_then(super::install_location)
    else {
        return json!({ "status": "empty" });
    };
    let mut evidence = json!({ "path": path.to_string_lossy() });
    if crate::delete::path::parse(&path).is_none() {
        evidence["status"] = json!("unsupportedPath");
        return evidence;
    }
    match fileinfo::inspect(&path) {
        Ok((facts, real)) => {
            evidence["status"] = json!("found");
            evidence["directory"] = json!(facts.directory);
            evidence["reparsePoint"] = json!(facts.reparse_tag != 0);
            evidence["fileId"] = json!(file_id_text(facts.id));
            evidence["realPath"] = match real {
                RealDir::Found(real) => json!(real.to_string_lossy()),
                other => json!(format!("{other:?}")),
            };
        }
        Err(OpenError::Missing) => evidence["status"] = json!("missing"),
        Err(OpenError::Failed(code)) => {
            evidence["status"] = json!("failed");
            evidence["code"] = json!(code);
        }
    }
    evidence["protection"] = match policy::resolve(app_dir, None) {
        Ok(roots) => match roots.check_one(&path) {
            Ok(()) => json!("allowed"),
            Err(reason) => json!(reason),
        },
        Err(_) => json!("rulesUnavailable"),
    };
    evidence
}

/// 실행 중인 작업의 대기를 멈춘다(그 작업일 때만). 제거 프로그램은 끝내지 않는다.
pub fn stop_waiting(service: &ProgramService, job: &str) -> bool {
    let slot = service.slot.lock().unwrap_or_else(|e| e.into_inner());
    if *slot == Slot::Job(job.to_string()) {
        service.stop.store(true, Ordering::SeqCst);
        true
    } else {
        false
    }
}

/// 시작 때 제거 기록을 열어 지난 제거 중 앱이 꺼졌던 작업을 확인한다(설계 4장 복구).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum LogStatus {
    /// `recovered`: 이번에 "확인 필요(중단됨)"를 붙인 작업 수.
    Ready {
        recovered: usize,
    },
    /// 다른 비움 창이 제거 중이라 건너뛰었다.
    Busy,
    Failed,
}

/// `recovered`는 이번에 붙인 수와 앞서 다른 명령이 붙이고 아직 알리지 않은 수의 합이다.
pub fn log_status(service: &ProgramService, dir: &Path, sources: &[Source]) -> LogStatus {
    match open_journal(service, dir, sources) {
        Ok(_) => LogStatus::Ready {
            recovered: service.take_recovered(),
        },
        Err(RunError::JournalBusy) => LogStatus::Busy,
        Err(_) => LogStatus::Failed,
    }
}
