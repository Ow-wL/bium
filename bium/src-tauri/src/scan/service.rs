//! 백그라운드 스캔 관리(F-SCAN-2). 한 번에 스캔 하나만 돌리고, 마지막 결과 하나만 메모리에 둔다.
//!
//! Tauri에 의존하지 않는다. 화면으로 보내는 일은 `send` 클로저로 받아서,
//! 실제 앱에서는 Tauri Channel로, 테스트에서는 Vec에 모으는 식으로 바꿔 끼운다.

use super::duplicates::{
    self, CandidateCounts, Candidates, DupFilePage, DupGroupPage, DupSummary, FoundGroup, MinSize,
    Progress, Stage,
};
use super::locations::{LocationReport, Measured, TempEntry};
use super::recommend::{self, AgePeriod, RecList};
use super::reveal::{RevealError, RevealTarget};
use super::system_paths::{self, SystemDirs};
use super::treemap::{self, Treemap};
use super::view::{self, ChildrenPage, QueryError, RowLocation, SkippedPage};
use super::{NodeId, ROOT_ID, ScanError, ScanTree, scan, volume};
use crate::delete::check;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::SystemTime;

mod delete_ops;
pub use delete_ops::{
    DeleteError, DeleteEvent, DupRequest, ExecStarted, LogStatus, PlanView, Target, begin_delete,
    log_file, open_for_delete, run_delete_worker,
};

/// 스캔마다 새로 붙는 번호. 화면과 주고받는 모든 요청·이벤트에 붙여,
/// 이전 스캔의 이벤트나 항목 ID가 새 스캔에 섞이지 않게 한다.
pub type ScanId = u64;

/// 화면으로 보내는 스캔 이벤트. JSON 모양: `{ "event": "progress", "data": { "scanId": 1, ... } }`
#[derive(Debug, Clone, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "event",
    content = "data"
)]
pub enum ScanEvent {
    Progress {
        scan_id: ScanId,
        files_scanned: u64,
        /// 지금까지 센 파일 크기의 합.
        bytes_scanned: u64,
        /// 드라이브 전체 스캔일 때만: 진행률의 분모로 쓸 드라이브 사용량. 어림값이다.
        estimated_total_bytes: Option<u64>,
        /// 표시용 문자열. 화면은 이 경로로 어떤 작업도 요청하지 않는다.
        current_dir: String,
    },
    Finished {
        scan_id: ScanId,
        summary: ScanSummary,
    },
    Failed {
        scan_id: ScanId,
        error: ErrorInfo,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanSummary {
    pub root_path: String,
    pub total_size: u64,
    pub file_count: u64,
    pub skipped_count: usize,
    pub cancelled: bool,
    pub partial: bool,
}

impl ScanSummary {
    fn of(tree: &ScanTree) -> Self {
        Self {
            root_path: tree.root_path.to_string_lossy().into_owned(),
            total_size: tree.root().size,
            file_count: tree.root().file_count,
            skipped_count: tree.skipped.len(),
            cancelled: tree.cancelled,
            partial: tree.is_partial(),
        }
    }
}

/// 화면에 보내는 오류. 문장 대신 종류(kind)만 보내고 번역은 화면에서 한다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrorInfo {
    pub kind: &'static str,
    /// Windows 오류 코드(있을 때만).
    pub code: Option<i32>,
}

impl From<&ScanError> for ErrorInfo {
    fn from(err: &ScanError) -> Self {
        let (kind, code) = match err {
            ScanError::Cancelled => ("cancelled", None),
            ScanError::NotFound => ("notFound", None),
            ScanError::NotADirectory => ("notADirectory", None),
            ScanError::RootIsLink => ("rootIsLink", None),
            ScanError::RootIsCloudOnly => ("rootIsCloudOnly", None),
            ScanError::AccessDenied => ("accessDenied", None),
            ScanError::Other(code) => ("other", *code),
        };
        Self { kind, code }
    }
}

/// 스캔을 시작하지 못한 이유. JSON 모양: `{ "kind": "alreadyRunning" }`
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum StartError {
    /// 이미 스캔 중이다. 먼저 취소하고 끝난 뒤에 다시 시작해야 한다.
    AlreadyRunning,
    /// 작업 스레드를 만들지 못했다.
    SpawnFailed,
}

/// 위치 측정 실패 이유. JSON 모양: `{ "kind": "cancelled" }`
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum MeasureError {
    /// 본 스캔 중이거나 이미 측정 중이다.
    AlreadyRunning,
    /// 요청한 화면의 스캔 결과가 이제 현재 결과가 아니다.
    StaleScan,
    /// 측정 중에 새 스캔이 시작되어 취소됐다. 결과는 버렸다.
    Cancelled,
    Failed,
}

/// 중복 찾기(v0.4)를 시작하지 못했거나 조회할 수 없는 이유. JSON 모양: `{ "kind": "staleScan" }`
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum DupError {
    /// 본 스캔, 위치 측정, 다른 중복 찾기 중 하나가 디스크를 읽고 있다.
    AlreadyRunning,
    /// 요청한 화면의 스캔 결과(또는 중복 찾기 결과)가 이제 현재 결과가 아니다.
    StaleScan,
    /// 네트워크 위치를 스캔한 결과다. 중복 찾기는 이 PC의 디스크만 읽는다.
    RemotePath,
    SpawnFailed,
    /// 그룹 번호가 범위를 벗어났다.
    InvalidGroup,
}

/// 중복 찾기 이벤트. JSON 모양: `{ "event": "progress", "data": { "dupId": 1, ... } }`
#[derive(Debug, Clone, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "event",
    content = "data"
)]
pub enum DupEvent {
    Progress {
        dup_id: u64,
        stage: Stage,
        files_done: u64,
        files_total: u64,
        bytes_done: u64,
        bytes_total: u64,
    },
    /// 결과를 저장한 뒤에 보낸다. 화면은 받자마자 그룹을 조회해도 된다.
    Finished { dup_id: u64, summary: DupSummary },
    /// 사용자가 취소했거나 새 스캔이 시작되어 멈췄다. 중간 결과는 버렸다.
    Cancelled { dup_id: u64 },
}

/// 화면이 새로고침된 뒤 현재 상태를 다시 알아낼 때 쓴다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanStatus {
    pub running_scan_id: Option<ScanId>,
    pub last_scan_id: Option<ScanId>,
    pub last_summary: Option<ScanSummary>,
    /// 결과 세대. 스캔이 끝나거나 삭제 결과를 반영할 때마다 늘어난다(설계 7.2). 바뀌면 화면은 목록을 다시 받는다.
    pub generation: u64,
    /// 임시 폴더에서 지운 파일처럼 본 결과에 반영하지 못한 삭제가 있었다(다시 스캔 안내).
    pub outdated: bool,
    /// 삭제를 준비하거나 실행하는 중이다.
    pub deleting: bool,
}

/// 스캔 시작이 허락됐을 때 받는 것. 작업 스레드로 옮겨 간다.
#[derive(Debug)]
pub struct Reservation {
    pub scan_id: ScanId,
    pub cancel: Arc<AtomicBool>,
    /// 작업 스레드가 실제로 끝날 때(이 값이 버려질 때) "돌고 있음"에서 빠진다(설계 7.1).
    _alive: Arc<()>,
}

struct Running {
    scan_id: ScanId,
    cancel: Arc<AtomicBool>,
}

/// 진행 중인 중복 찾기.
struct DupRunning {
    dup_id: u64,
    cancel: Arc<AtomicBool>,
}

/// 마지막 중복 찾기 결과. 스캔 번호와 작업 번호가 모두 맞을 때만 조회된다.
struct DupDone {
    dup_id: u64,
    scan_id: ScanId,
    groups: Vec<FoundGroup>,
    /// 지금 그룹에 맞춘 요약. 삭제를 반영하면 번호와 함께 다시 계산한다.
    summary: DupSummary,
}

/// 지금 중복 찾기 결과의 상태(화면이 다시 그려질 때 이어 보이기 위해).
/// JSON 모양: `{ "kind": "done", "summary": {...} }`, `{ "kind": "none" }`
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum DupStatus {
    /// 결과가 없다(찾은 적 없음, 새 스캔·새 찾기로 지움).
    None,
    Done {
        summary: DupSummary,
    },
    /// 삭제 결과를 확인할 수 없어 결과를 지웠다(v0.6 설계 4장). 다시 찾아야 한다.
    Cleared,
}

/// 중복 찾기 시작이 허락됐을 때 받는 것. 후보는 잠금 안에서 복사해 두었다(트리를 붙잡지 않는다).
pub struct DupReservation {
    pub dup_id: u64,
    pub scan_id: ScanId,
    pub min_size: MinSize,
    pub cancel: Arc<AtomicBool>,
    pub candidates: Candidates,
    _alive: Arc<()>,
}

struct Completed {
    scan_id: ScanId,
    tree: ScanTree,
    summary: ScanSummary,
}

impl Inner {
    /// 디스크를 읽거나 쓰는 작업이 실제로 돌고 있거나 예약돼 있다.
    fn disk_busy(&self) -> bool {
        self.running.is_some()
            || self.measuring.is_some()
            || self.dup_running.is_some()
            || self.delete.is_some()
            || Arc::strong_count(&self.workers) > 1
    }
}

#[derive(Default)]
struct Inner {
    next_scan_id: ScanId,
    running: Option<Running>,
    last: Option<Completed>,
    /// 위치 측정(F-REC-3). 본 스캔과 번호를 따로 쓴다. 측정 중에도 본 스캔 결과는 그대로 조회할 수 있다.
    next_measure_id: u64,
    measuring: Option<Running>,
    /// 마지막 측정의 번호와 임시 파일 목록의 실제 경로·측정 값(탐색기에서 보기, 삭제 준비).
    temp_entries: Option<(u64, Vec<TempEntry>)>,
    /// 중복 찾기(v0.4). 위치 측정처럼 번호를 따로 쓴다.
    next_dup_id: u64,
    dup_running: Option<DupRunning>,
    dup_last: Option<DupDone>,
    /// 삭제 반영이 중복 결과를 지웠다(화면 알림용). 새 스캔·새 찾기를 시작하면 내린다.
    dup_cleared: bool,
    /// 디스크 작업 스레드의 생존 표시. 예약마다 복제본을 작업에 넘기고, 작업 스레드가 실제로 끝나 복제본이
    /// 버려지면 참조 수가 줄어든다. 예약이 지워졌어도(새 스캔이 측정을 취소) 스레드가 돌고 있으면 센다.
    workers: Arc<()>,
    /// 결과 세대(`ScanStatus::generation`).
    generation: u64,
    /// 삭제 준비·실행 중(설계 7.1). 이때는 스캔·측정·중복 찾기를 시작하지 않는다.
    delete: Option<delete_ops::Slot>,
    /// 마지막으로 준비한 삭제 계획(하나만, 한 번 실행하면 사라진다).
    plan: Option<delete_ops::StoredPlan>,
    next_plan_id: u64,
    /// 결과를 확인할 수 없었던 항목. 다시 스캔할 때까지 다시 준비하지 못하게 막는다.
    pending: Vec<delete_ops::Pending>,
    /// 본 결과에 반영하지 못한 삭제가 있었다.
    outdated: bool,
}

/// Tauri의 managed state로 등록되는 스캔 관리자.
/// 여러 명령(시작, 취소, 상태)이 동시에 부를 수 있으므로 상태를 `Mutex`로 감싼다.
#[derive(Default)]
pub struct ScanService {
    inner: Mutex<Inner>,
    /// 주의 표시에 쓰는 시스템 폴더 위치. 처음 쓸 때 한 번만 읽는다(잠금 밖에서).
    system_dirs: OnceLock<SystemDirs>,
    /// 앱 설정 폴더(보호 규칙에 넣는다). 앱이 시작할 때 알려 준다. 없으면 목록 행에 삭제 표시를 하지 않는다.
    app_dir: OnceLock<PathBuf>,
    /// 목록 행 표시용 보호 규칙. 처음 읽는 데 성공하면 담아 둔다(잠금 밖에서 읽는다).
    /// 준비·실행은 이것을 쓰지 않고 매번 새로 읽는다. 그래서 행 표시는 안내이고, 판정은 준비 단계가 한다.
    mark_rules: OnceLock<delete_ops::MarkRules>,
    /// 앱 시작 때의 삭제 기록 확인 결과(처음 성공한 것). 기록을 다시 열면 이미 "확인 필요"를 붙인 항목은
    /// 세지 않으므로, 화면이 다시 물어도(새로고침, 개발 모드의 두 번 실행) 같은 알림을 보이려고 기억한다.
    startup_log: Mutex<Option<delete_ops::LogStatus>>,
}

impl ScanService {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        // 다른 스레드가 잠금을 쥔 채 패닉했어도 상태 자체는 단순 값이라 계속 쓸 수 있다.
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// 스캔 하나를 예약한다. 확인·번호 발급·등록을 잠금 한 번 안에서 해서
    /// 두 요청이 동시에 와도 하나만 통과한다.
    pub fn reserve(&self) -> Result<Reservation, StartError> {
        let mut inner = self.lock();
        // 삭제 준비·실행 중에는 스캔을 시작하지 않는다(측정·중복처럼 취소하고 먼저 가지 않는다).
        if inner.running.is_some() || inner.delete.is_some() {
            return Err(StartError::AlreadyRunning);
        }
        inner.plan = None;
        // 위치 측정과 본 스캔이 함께 디스크를 읽지 않게, 새 스캔이 먼저다. 측정은 곧 멈추고 결과는 버려진다.
        if let Some(measuring) = inner.measuring.take() {
            measuring.cancel.store(true, Ordering::Relaxed);
        }
        // 중복 찾기도 멈추고 결과를 버린다. 결과는 이전 스캔의 항목 ID를 쓰기 때문이다.
        // 작업은 후보를 복사해 갔으므로 이전 트리를 붙잡고 있지 않다(새 트리와 메모리가 겹치지 않음).
        if let Some(dup) = inner.dup_running.take() {
            dup.cancel.store(true, Ordering::Relaxed);
        }
        inner.dup_last = None;
        inner.dup_cleared = false;
        inner.next_scan_id += 1;
        let scan_id = inner.next_scan_id;
        let cancel = Arc::new(AtomicBool::new(false));
        inner.running = Some(Running {
            scan_id,
            cancel: Arc::clone(&cancel),
        });
        Ok(Reservation {
            scan_id,
            cancel,
            _alive: Arc::clone(&inner.workers),
        })
    }

    /// 스레드를 만들지 못했을 때 예약을 되돌린다. 안 그러면 계속 "이미 스캔 중"이 된다.
    pub fn release(&self, scan_id: ScanId) {
        let mut inner = self.lock();
        if inner.running.as_ref().is_some_and(|r| r.scan_id == scan_id) {
            inner.running = None;
        }
    }

    /// 실행 중인 스캔의 번호가 맞을 때만 취소 신호를 켠다. 실제로 멈추는 것은 조금 뒤다.
    pub fn cancel(&self, scan_id: ScanId) -> bool {
        let inner = self.lock();
        match &inner.running {
            Some(running) if running.scan_id == scan_id => {
                running.cancel.store(true, Ordering::Relaxed);
                true
            }
            _ => false,
        }
    }

    pub fn status(&self) -> ScanStatus {
        let inner = self.lock();
        ScanStatus {
            running_scan_id: inner.running.as_ref().map(|r| r.scan_id),
            last_scan_id: inner.last.as_ref().map(|c| c.scan_id),
            last_summary: inner.last.as_ref().map(|c| c.summary.clone()),
            generation: inner.generation,
            outdated: inner.outdated,
            deleting: inner.delete.is_some(),
        }
    }

    /// 폴더의 바로 아래 항목을 페이지 단위로 조회한다. `node_id`가 없으면 루트.
    pub fn children_page(
        &self,
        scan_id: ScanId,
        node_id: Option<NodeId>,
        offset: u32,
        limit: u32,
    ) -> Result<ChildrenPage, QueryError> {
        let rules = self.mark_rules();
        let inner = self.lock();
        let tree = result_tree(&inner, scan_id)?;
        let mut page =
            view::children_page(tree, scan_id, node_id.unwrap_or(ROOT_ID), offset, limit)?;
        if let Some(rules) = rules {
            let marker = delete_ops::Marker {
                rules,
                pending: &inner.pending,
            };
            for item in &mut page.items {
                item.block = marker.node(tree, item.id);
            }
        }
        Ok(page)
    }

    /// 건너뛴 항목(F-SCAN-5)을 페이지 단위로 조회한다.
    pub fn skipped_page(
        &self,
        scan_id: ScanId,
        offset: u32,
        limit: u32,
    ) -> Result<SkippedPage, QueryError> {
        self.with_result(scan_id, |tree| {
            Ok(view::skipped_page(tree, scan_id, offset, limit))
        })
    }

    /// 트리맵에 그릴 항목을 고른다(F-VIZ-1). 작업량은 `max_nodes`에 비례한다(`treemap` 모듈 설명).
    pub fn treemap(
        &self,
        scan_id: ScanId,
        node_id: Option<NodeId>,
        max_nodes: u32,
        min_share: f64,
        max_depth: u8,
    ) -> Result<Treemap, QueryError> {
        self.with_result(scan_id, |tree| {
            treemap::treemap(
                tree,
                scan_id,
                node_id.unwrap_or(ROOT_ID),
                max_nodes,
                min_share,
                max_depth,
            )
        })
    }

    /// `folder` 목록에서 `node_id`가 속한 행(F-VIZ-5). 트리맵에서 고른 항목을 목록에서 보여 줄 때 쓴다.
    pub fn locate_row(
        &self,
        scan_id: ScanId,
        folder: Option<NodeId>,
        node_id: NodeId,
    ) -> Result<Option<RowLocation>, QueryError> {
        self.with_result(scan_id, |tree| {
            view::locate_row(tree, folder.unwrap_or(ROOT_ID), node_id)
        })
    }

    /// 탐색기에서 보기 대상의 경로 정보만 꺼낸다. 파일 시스템 확인은 잠금 밖에서 한다.
    pub fn reveal_target(
        &self,
        scan_id: ScanId,
        node_id: NodeId,
    ) -> Result<RevealTarget, RevealError> {
        self.with_result(scan_id, |tree| {
            RevealTarget::of(tree, node_id).ok_or(QueryError::InvalidNode)
        })
        .map_err(|err| match err {
            QueryError::StaleScan => RevealError::StaleScan,
            QueryError::InvalidNode | QueryError::NotADirectory => RevealError::InvalidNode,
        })
    }

    /// 크기 상위 파일(F-REC-1).
    pub fn large_files(&self, scan_id: ScanId, limit: u32) -> Result<RecList, QueryError> {
        let dirs = self.system_dirs();
        self.rec_list(scan_id, |tree| {
            recommend::large_files(tree, scan_id, limit, dirs)
        })
    }

    /// 추천 목록을 만들고 행마다 삭제 표시를 붙인다.
    fn rec_list(
        &self,
        scan_id: ScanId,
        make: impl FnOnce(&ScanTree) -> RecList,
    ) -> Result<RecList, QueryError> {
        let rules = self.mark_rules();
        let inner = self.lock();
        let tree = result_tree(&inner, scan_id)?;
        let mut list = make(tree);
        if let Some(rules) = rules {
            let marker = delete_ops::Marker {
                rules,
                pending: &inner.pending,
            };
            for item in &mut list.items {
                item.block = marker.node(tree, item.id);
            }
        }
        Ok(list)
    }

    /// 오래 수정되지 않은 큰 파일(F-REC-2). 기준 시각은 요청을 받은 때다.
    pub fn old_files(
        &self,
        scan_id: ScanId,
        period: AgePeriod,
        min_size: u64,
        limit: u32,
    ) -> Result<RecList, QueryError> {
        let dirs = self.system_dirs();
        let now = SystemTime::now();
        self.rec_list(scan_id, |tree| {
            recommend::old_files(tree, scan_id, now, period, min_size, limit, dirs)
        })
    }

    fn system_dirs(&self) -> &SystemDirs {
        self.system_dirs.get_or_init(SystemDirs::current)
    }

    /// 앱 설정 폴더를 알려 준다(앱 시작 때 한 번).
    pub fn set_app_dir(&self, dir: PathBuf) {
        let _ = self.app_dir.set(dir);
    }

    /// 목록 행 표시용 규칙. 설정 폴더를 모르면(시험 등) 표시하지 않는다(바깥 `None`).
    /// 읽지 못했으면 안쪽 `None`(모든 파일을 "보호 경로를 확인할 수 없음"으로 표시).
    /// 실패는 담아 두지 않는다: 시작 때의 일시 오류가 풀리면 다음 목록 조회에서 다시 읽는다.
    /// 잠금을 잡기 전에 부른다: 읽을 때 디스크와 레지스트리를 본다.
    pub fn mark_rules(&self) -> Option<Option<&delete_ops::MarkRules>> {
        let dir = self.app_dir.get()?;
        if let Some(rules) = self.mark_rules.get() {
            return Some(Some(rules));
        }
        match check::Context::load(dir, None) {
            Ok(rules) => {
                // 동시에 읽었으면 먼저 담긴 쪽을 쓴다(내용은 같다).
                let _ = self.mark_rules.set(rules);
                Some(self.mark_rules.get())
            }
            Err(_) => Some(None),
        }
    }

    /// 앱 시작 때의 삭제 기록 상태(설계 6장). 처음 `Ready`를 얻으면 기억해 두고 그 뒤에는 그대로 돌려준다.
    /// 동시에 물으면 한쪽이 기다린다(둘이 함께 열면 하나가 `Busy`를 받아 알림을 놓치므로).
    pub fn startup_log_status(&self, app_dir: &Path) -> delete_ops::LogStatus {
        let mut cached = self
            .startup_log
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(status) = cached.as_ref() {
            return status.clone();
        }
        let status = delete_ops::log_status(app_dir);
        if matches!(status, delete_ops::LogStatus::Ready { .. }) {
            *cached = Some(status.clone());
        }
        status
    }

    /// 위치 측정 하나를 예약한다. `scan_id`는 측정을 요청한 결과 화면의 스캔 번호다.
    /// 그 결과가 이제 현재 결과가 아니면(새 스캔) 거절해, 이전 화면의 요청이 새 화면에 섞이지 않게 한다.
    /// 본 스캔 중이거나 이미 측정 중이어도 거절한다.
    pub fn reserve_measure(&self, scan_id: ScanId) -> Result<Reservation, MeasureError> {
        let mut inner = self.lock();
        // 디스크를 쓰는 작업은 한 번에 하나: 본 스캔, 위치 측정, 중복 찾기, 삭제.
        if inner.disk_busy() {
            return Err(MeasureError::AlreadyRunning);
        }
        if !inner.last.as_ref().is_some_and(|c| c.scan_id == scan_id) {
            return Err(MeasureError::StaleScan);
        }
        inner.next_measure_id += 1;
        let id = inner.next_measure_id;
        let cancel = Arc::new(AtomicBool::new(false));
        inner.measuring = Some(Running {
            scan_id: id,
            cancel: Arc::clone(&cancel),
        });
        Ok(Reservation {
            scan_id: id,
            cancel,
            _alive: Arc::clone(&inner.workers),
        })
    }

    /// 측정이 끝나면 임시 파일 경로를 남기고 보고서를 돌려준다.
    /// 그사이 취소됐거나(새 스캔 시작 포함) 다른 측정으로 바뀌었으면 `None`(결과를 버린다).
    pub fn finish_measure(
        &self,
        measure_id: u64,
        mut measured: Measured,
    ) -> Option<LocationReport> {
        let rules = self.mark_rules();
        let mut inner = self.lock();
        let current = inner
            .measuring
            .as_ref()
            .is_some_and(|m| m.scan_id == measure_id && !m.cancel.load(Ordering::Relaxed));
        if inner
            .measuring
            .as_ref()
            .is_some_and(|m| m.scan_id == measure_id)
        {
            inner.measuring = None;
        }
        if !current {
            return None;
        }
        if let Some(rules) = rules {
            let marker = delete_ops::Marker {
                rules,
                pending: &inner.pending,
            };
            for (file, entry) in measured
                .report
                .temp_files
                .iter_mut()
                .zip(&measured.temp_entries)
            {
                file.block = marker.path(&entry.path, false);
            }
        }
        inner.temp_entries = Some((measure_id, measured.temp_entries));
        Some(measured.report)
    }

    /// 측정 작업이 `finish_measure`에 닿지 못하고 끝났을 때(작업 스레드 패닉) 예약을 푼다.
    /// 안 그러면 계속 "이미 측정 중"이 되어 다시 측정할 수 없다.
    pub fn abandon_measure(&self, measure_id: u64) {
        let mut inner = self.lock();
        if inner
            .measuring
            .as_ref()
            .is_some_and(|m| m.scan_id == measure_id)
        {
            inner.measuring = None;
        }
    }

    /// 마지막 측정의 임시 파일 경로. 다른 측정의 번호면 `None`.
    pub fn temp_file_path(&self, measure_id: u64, index: u32) -> Option<PathBuf> {
        let inner = self.lock();
        match &inner.temp_entries {
            Some((id, entries)) if *id == measure_id => {
                entries.get(index as usize).map(|e| e.path.clone())
            }
            _ => None,
        }
    }

    /// 중복 찾기 하나를 예약하고 후보를 고른다(F-DUP-1 ~ 3). `scan_id`는 요청한 결과 화면의 스캔 번호다.
    /// 확인·후보 고르기·등록을 잠금 한 번 안에서 한다. 후보 고르기는 디스크를 읽지 않는다.
    pub fn reserve_duplicates(
        &self,
        scan_id: ScanId,
        min_size: MinSize,
    ) -> Result<DupReservation, DupError> {
        // 시스템 폴더 위치는 COM을 쓰므로 잠금 밖에서 먼저 읽어 둔다.
        let dirs = self.system_dirs();
        let mut inner = self.lock();
        if inner.disk_busy() {
            return Err(DupError::AlreadyRunning);
        }
        let tree = match &inner.last {
            Some(completed) if completed.scan_id == scan_id => &completed.tree,
            _ => return Err(DupError::StaleScan),
        };
        if system_paths::is_remote(&tree.root_path) {
            return Err(DupError::RemotePath);
        }
        let candidates = duplicates::candidates(tree, min_size, dirs);
        inner.next_dup_id += 1;
        let dup_id = inner.next_dup_id;
        let cancel = Arc::new(AtomicBool::new(false));
        inner.dup_running = Some(DupRunning {
            dup_id,
            cancel: Arc::clone(&cancel),
        });
        // 새로 찾기 시작하면 이전 결과는 버린다.
        inner.dup_last = None;
        inner.dup_cleared = false;
        Ok(DupReservation {
            dup_id,
            scan_id,
            min_size,
            cancel,
            candidates,
            _alive: Arc::clone(&inner.workers),
        })
    }

    /// 진행 중인 중복 찾기의 번호가 맞을 때만 취소 신호를 켠다.
    pub fn cancel_duplicates(&self, dup_id: u64) -> bool {
        let inner = self.lock();
        match &inner.dup_running {
            Some(dup) if dup.dup_id == dup_id => {
                dup.cancel.store(true, Ordering::Relaxed);
                true
            }
            _ => false,
        }
    }

    /// 중복 찾기가 끝나면 상태에 반영하고 마지막 이벤트를 돌려준다.
    /// 그사이 취소됐거나 새 스캔이 시작됐으면 결과를 버리고 `Cancelled`.
    /// 결과를 먼저 저장하고 나서 이벤트를 보내므로, 화면이 "끝남"을 받고 바로 조회해도 결과가 있다.
    fn finish_duplicates(
        &self,
        dup_id: u64,
        scan_id: ScanId,
        min_size: MinSize,
        counts: &CandidateCounts,
        outcome: Option<duplicates::Outcome>,
    ) -> Option<DupEvent> {
        let mut inner = self.lock();
        let mine = inner
            .dup_running
            .as_ref()
            .is_some_and(|d| d.dup_id == dup_id);
        if !mine {
            // 이미 새 스캔이 이 작업을 치웠다. 화면은 새 스캔 쪽을 보고 있다.
            return None;
        }
        let cancelled = inner
            .dup_running
            .as_ref()
            .is_some_and(|d| d.cancel.load(Ordering::Relaxed));
        inner.dup_running = None;
        let scan_current =
            inner.running.is_none() && inner.last.as_ref().is_some_and(|c| c.scan_id == scan_id);
        match outcome {
            Some(outcome) if !cancelled && scan_current => {
                let summary = DupSummary::of(dup_id, scan_id, min_size, counts, &outcome);
                inner.dup_last = Some(DupDone {
                    dup_id,
                    scan_id,
                    groups: outcome.groups,
                    summary: summary.clone(),
                });
                Some(DupEvent::Finished { dup_id, summary })
            }
            _ => Some(DupEvent::Cancelled { dup_id }),
        }
    }

    /// 작업 스레드가 `finish_duplicates`에 닿지 못하고 끝났을 때(패닉, 스레드 생성 실패) 예약을 푼다.
    pub fn abandon_duplicates(&self, dup_id: u64) {
        let mut inner = self.lock();
        if inner
            .dup_running
            .as_ref()
            .is_some_and(|d| d.dup_id == dup_id)
        {
            inner.dup_running = None;
        }
    }

    /// 중복 그룹 목록(낭비 용량 순)을 페이지로.
    pub fn duplicate_groups(
        &self,
        dup_id: u64,
        offset: u32,
        limit: u32,
    ) -> Result<DupGroupPage, DupError> {
        self.with_duplicates(dup_id, |groups| {
            Ok(duplicates::group_page(dup_id, groups, offset, limit))
        })
    }

    /// 한 그룹의 파일 목록을 페이지로. 행마다 "지울 수 없음" 표시(경로 규칙)를 붙인다.
    pub fn duplicate_files(
        &self,
        dup_id: u64,
        group: u32,
        offset: u32,
        limit: u32,
    ) -> Result<DupFilePage, DupError> {
        let dirs = self.system_dirs();
        let rules = self.mark_rules();
        let inner = self.lock();
        if inner.running.is_some() {
            return Err(DupError::StaleScan);
        }
        let (done, last) = match (&inner.dup_last, &inner.last) {
            (Some(done), Some(last)) if done.dup_id == dup_id && done.scan_id == last.scan_id => {
                (done, last)
            }
            _ => return Err(DupError::StaleScan),
        };
        let found = done
            .groups
            .get(group as usize)
            .ok_or(DupError::InvalidGroup)?;
        let mut page = duplicates::file_page(dup_id, group, found, offset, limit, dirs);
        if let Some(rules) = rules {
            let marker = delete_ops::Marker {
                rules,
                pending: &inner.pending,
            };
            for item in &mut page.items {
                item.block = marker.node(&last.tree, item.id);
            }
        }
        Ok(page)
    }

    /// `scan_id` 화면이 이어 보일 중복 찾기 결과.
    pub fn duplicate_status(&self, scan_id: ScanId) -> DupStatus {
        let inner = self.lock();
        let current =
            inner.running.is_none() && inner.last.as_ref().is_some_and(|c| c.scan_id == scan_id);
        if !current {
            return DupStatus::None;
        }
        match &inner.dup_last {
            Some(done) if done.scan_id == scan_id => DupStatus::Done {
                summary: done.summary.clone(),
            },
            Some(_) => DupStatus::None,
            None if inner.dup_cleared => DupStatus::Cleared,
            None => DupStatus::None,
        }
    }

    /// 중복 찾기 결과가 지금 유효할 때만(작업 번호와 그 스캔이 모두 현재) `f`를 실행한다.
    fn with_duplicates<T>(
        &self,
        dup_id: u64,
        f: impl FnOnce(&[FoundGroup]) -> Result<T, DupError>,
    ) -> Result<T, DupError> {
        let inner = self.lock();
        if inner.running.is_some() {
            return Err(DupError::StaleScan);
        }
        match (&inner.dup_last, &inner.last) {
            (Some(done), Some(last)) if done.dup_id == dup_id && done.scan_id == last.scan_id => {
                f(&done.groups)
            }
            _ => Err(DupError::StaleScan),
        }
    }

    /// `scan_id`의 결과가 아직 현재 결과인지. 오래 걸리는 작업 끝에 다시 확인할 때 쓴다.
    pub fn is_current(&self, scan_id: ScanId) -> bool {
        let inner = self.lock();
        inner.running.is_none() && inner.last.as_ref().is_some_and(|c| c.scan_id == scan_id)
    }

    /// `scan_id`의 결과가 지금 유효할 때만 `f`를 실행한다.
    ///
    /// 새 스캔이 예약된 순간부터는(이전 결과가 아직 메모리에 있어도) 거절한다.
    /// 잠금 안에서는 작은 응답 값만 만들어 돌려주므로 트리를 복제하거나 오래 붙잡지 않는다.
    fn with_result<T>(
        &self,
        scan_id: ScanId,
        f: impl FnOnce(&ScanTree) -> Result<T, QueryError>,
    ) -> Result<T, QueryError> {
        let inner = self.lock();
        f(result_tree(&inner, scan_id)?)
    }

    /// 이전 결과를 꺼낸다. 호출한 쪽이 잠금 밖에서 버리게 해서,
    /// 큰 트리를 해제하는 동안 다른 명령이 기다리지 않게 한다.
    fn take_last(&self) -> Option<Completed> {
        self.lock().last.take()
    }

    /// 스캔이 끝나면 상태에 반영하고, 화면에 보낼 마지막 이벤트를 돌려준다.
    /// 이 스캔이 이미 현재 스캔이 아니면 아무것도 바꾸지 않고 `None`.
    fn complete(&self, scan_id: ScanId, result: Result<ScanTree, ScanError>) -> Option<ScanEvent> {
        let mut inner = self.lock();
        if !inner.running.as_ref().is_some_and(|r| r.scan_id == scan_id) {
            return None;
        }
        inner.running = None;
        // 결과를 먼저 저장하고 나서 이벤트를 보낸다. 화면이 "끝남"을 받고 바로 조회해도 결과가 있다.
        Some(match result {
            Ok(tree) => {
                inner.generation += 1;
                inner.pending.clear();
                inner.outdated = false;
                let summary = ScanSummary::of(&tree);
                inner.last = Some(Completed {
                    scan_id,
                    tree,
                    summary: summary.clone(),
                });
                ScanEvent::Finished { scan_id, summary }
            }
            Err(err) => ScanEvent::Failed {
                scan_id,
                error: ErrorInfo::from(&err),
            },
        })
    }
}

/// 작업 스레드에서 실행하는 본체. 스캔을 돌리고 진행·완료를 `send`로 보낸다.
///
/// `send`가 실패해도(화면이 새로고침되어 받을 곳이 없음) 스캔은 계속하고 결과를 저장한다.
/// 화면은 다시 뜰 때 `status()`로 상태를 되찾는다.
pub fn run_worker(
    service: &ScanService,
    reservation: Reservation,
    root: PathBuf,
    send: impl Fn(ScanEvent),
) {
    let scan_id = reservation.scan_id;
    // 예상치 못한 패닉(개발 모드)이 나도 "스캔 중" 상태가 영원히 남지 않게 한다.
    let mut guard = ReleaseOnDrop {
        service,
        scan_id,
        armed: true,
    };

    // 새 트리를 만들기 전에 이전 트리를 버린다. 100만 항목 트리 두 개가 동시에 메모리에 있지 않게.
    drop(service.take_last());

    // 드라이브 전체를 스캔할 때만 진행률을 어림할 수 있다. 시작할 때 한 번만 읽는다.
    let estimated_total_bytes = volume::estimated_total_bytes(&root);

    let result = scan(&root, &reservation.cancel, |progress| {
        send(ScanEvent::Progress {
            scan_id,
            files_scanned: progress.files_scanned,
            bytes_scanned: progress.bytes_scanned,
            estimated_total_bytes,
            current_dir: progress.current_dir.to_string_lossy().into_owned(),
        });
    });

    let final_event = service.complete(scan_id, result);
    guard.armed = false;
    // 잠금을 푼 뒤에 보낸다.
    if let Some(event) = final_event {
        send(event);
    }
}

/// 중복 찾기 작업 스레드의 본체. 진행·완료를 `send`로 보낸다.
pub fn run_duplicates_worker(
    service: &ScanService,
    reservation: DupReservation,
    send: impl Fn(DupEvent),
) {
    let DupReservation {
        dup_id,
        scan_id,
        min_size,
        cancel,
        candidates,
        _alive,
    } = reservation;
    // 예상치 못한 패닉이 나도 "중복 찾는 중" 상태가 영원히 남지 않게 한다.
    let mut guard = AbandonDupOnDrop {
        service,
        dup_id,
        armed: true,
    };
    let counts = CandidateCounts::from(&candidates);
    let outcome = duplicates::find(candidates, &cancel, |p: &Progress| {
        send(DupEvent::Progress {
            dup_id,
            stage: p.stage,
            files_done: p.files_done,
            files_total: p.files_total,
            bytes_done: p.bytes_done,
            bytes_total: p.bytes_total,
        });
    });
    let final_event = service.finish_duplicates(dup_id, scan_id, min_size, &counts, outcome);
    guard.armed = false;
    if let Some(event) = final_event {
        send(event);
    }
}

struct AbandonDupOnDrop<'a> {
    service: &'a ScanService,
    dup_id: u64,
    armed: bool,
}

impl Drop for AbandonDupOnDrop<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.service.abandon_duplicates(self.dup_id);
        }
    }
}

struct ReleaseOnDrop<'a> {
    service: &'a ScanService,
    scan_id: ScanId,
    armed: bool,
}

impl Drop for ReleaseOnDrop<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.service.release(self.scan_id);
        }
    }
}

/// 조회할 수 있는 결과 트리. 스캔 중이거나 다른 스캔의 번호면 `StaleScan`.
fn result_tree(inner: &Inner, scan_id: ScanId) -> Result<&ScanTree, QueryError> {
    if inner.running.is_some() {
        return Err(QueryError::StaleScan);
    }
    match &inner.last {
        Some(completed) if completed.scan_id == scan_id => Ok(&completed.tree),
        _ => Err(QueryError::StaleScan),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    /// 작업 스레드 없이 `run_worker`를 직접 돌리고 보낸 이벤트를 모은다.
    fn run_and_collect(service: &ScanService, root: &std::path::Path) -> Vec<ScanEvent> {
        let reservation = service.reserve().unwrap();
        let events = Mutex::new(Vec::new());
        run_worker(service, reservation, root.to_path_buf(), |event| {
            events.lock().unwrap().push(event);
        });
        events.into_inner().unwrap()
    }

    #[test]
    fn only_one_scan_can_run() {
        let service = ScanService::default();
        let first = service.reserve().unwrap();
        assert_eq!(service.reserve().unwrap_err(), StartError::AlreadyRunning);
        assert_eq!(service.status().running_scan_id, Some(first.scan_id));
    }

    fn measured(id: u64) -> Measured {
        Measured {
            report: LocationReport {
                measure_id: id,
                measured_at: 0,
                locations: Vec::new(),
                temp_files: Vec::new(),
            },
            temp_entries: vec![TempEntry {
                path: PathBuf::from(r"C:\t\a.tmp"),
                size: 1,
                modified: None,
            }],
        }
    }

    #[test]
    fn measuring_keeps_results_and_yields_to_a_new_scan() {
        let tmp = TempDir::new().unwrap();
        fs::write(tmp.path().join("a.bin"), b"abc").unwrap();
        let service = ScanService::default();
        run_and_collect(&service, tmp.path());
        let scan_id = service.status().last_scan_id.unwrap();

        // 측정 중에도 본 스캔 결과는 조회할 수 있다. 측정은 한 번에 하나.
        assert_eq!(
            service.reserve_measure(scan_id + 1).unwrap_err(),
            MeasureError::StaleScan
        );
        let m = service.reserve_measure(scan_id).unwrap();
        assert!(service.large_files(scan_id, 10).is_ok());
        assert_eq!(
            service.reserve_measure(scan_id).unwrap_err(),
            MeasureError::AlreadyRunning
        );
        assert!(
            service
                .finish_measure(m.scan_id, measured(m.scan_id))
                .is_some()
        );
        assert!(service.temp_file_path(m.scan_id, 0).is_some());
        assert!(service.temp_file_path(m.scan_id, 1).is_none());
        assert!(service.temp_file_path(m.scan_id + 1, 0).is_none());
        // 작업 스레드가 끝나면 예약 값이 버려진다(그때 "돌고 있음"에서 빠진다).
        drop(m);

        // 새 스캔을 예약하면 진행 중인 측정은 취소되고 그 결과는 버려진다.
        let m2 = service.reserve_measure(scan_id).unwrap();
        let scan = service.reserve().unwrap();
        assert!(m2.cancel.load(Ordering::Relaxed));
        assert!(
            service
                .finish_measure(m2.scan_id, measured(m2.scan_id))
                .is_none()
        );
        drop(m2);
        // 본 스캔 중에는 측정을 시작하지 않는다.
        assert_eq!(
            service.reserve_measure(scan_id).unwrap_err(),
            MeasureError::AlreadyRunning
        );
        service.release(scan.scan_id);
        drop(scan);

        // 작업이 끝을 알리지 못하고 사라져도(패닉) 예약을 풀면 다시 측정할 수 있다.
        let m3 = service.reserve_measure(scan_id).unwrap();
        service.abandon_measure(m3.scan_id + 1);
        assert!(service.reserve_measure(scan_id).is_err());
        service.abandon_measure(m3.scan_id);
        drop(m3);
        assert!(service.reserve_measure(scan_id).is_ok());
    }

    #[test]
    fn duplicates_are_bound_to_the_scan_and_yield_to_a_new_scan() {
        let tmp = TempDir::new().unwrap();
        let data = vec![5u8; 120 * 1024];
        fs::write(tmp.path().join("a.bin"), &data).unwrap();
        fs::write(tmp.path().join("b.bin"), &data).unwrap();
        let service = ScanService::default();
        run_and_collect(&service, tmp.path());
        let scan_id = service.status().last_scan_id.unwrap();

        assert_eq!(
            service
                .reserve_duplicates(scan_id + 1, MinSize::Kb100)
                .err(),
            Some(DupError::StaleScan)
        );
        let dup = service.reserve_duplicates(scan_id, MinSize::Kb100).unwrap();
        assert_eq!(dup.candidates.files, 2);
        // 디스크를 읽는 작업은 한 번에 하나.
        assert_eq!(
            service.reserve_duplicates(scan_id, MinSize::Kb100).err(),
            Some(DupError::AlreadyRunning)
        );
        assert_eq!(
            service.reserve_measure(scan_id).unwrap_err(),
            MeasureError::AlreadyRunning
        );
        // 중복 찾기 중에도 용량 지도 조회는 된다.
        assert!(service.children_page(scan_id, None, 0, 10).is_ok());

        let dup_id = dup.dup_id;
        let events = Mutex::new(Vec::new());
        run_duplicates_worker(&service, dup, |e| events.lock().unwrap().push(e));
        let events = events.into_inner().unwrap();
        let Some(DupEvent::Finished { summary, .. }) = events.last() else {
            panic!("마지막은 Finished: {events:?}");
        };
        assert_eq!((summary.group_count, summary.wasted), (1, 120 * 1024));
        let page = service.duplicate_groups(dup_id, 0, 10).unwrap();
        assert_eq!(page.total, 1);
        let files = service.duplicate_files(dup_id, 0, 0, 10).unwrap();
        assert_eq!(files.total, 2);
        assert_eq!(
            service.duplicate_files(dup_id, 1, 0, 10).unwrap_err(),
            DupError::InvalidGroup
        );
        assert_eq!(
            service.duplicate_groups(dup_id + 1, 0, 10).unwrap_err(),
            DupError::StaleScan
        );

        // 진행 중에 새 스캔이 예약되면: 취소 신호가 켜지고, 늦게 끝난 작업은 아무것도 남기지 않는다.
        let dup2 = service.reserve_duplicates(scan_id, MinSize::Kb100).unwrap();
        // 새로 찾기 시작하면 이전 결과는 버린다.
        assert!(service.duplicate_groups(dup_id, 0, 10).is_err());
        let cancel = Arc::clone(&dup2.cancel);
        let scan = service.reserve().unwrap();
        assert!(cancel.load(Ordering::Relaxed));
        let events = Mutex::new(Vec::new());
        run_duplicates_worker(&service, dup2, |e| events.lock().unwrap().push(e));
        assert!(
            events
                .into_inner()
                .unwrap()
                .iter()
                .all(|e| !matches!(e, DupEvent::Finished { .. }))
        );
        service.release(scan.scan_id);
        drop(scan);

        // 사용자가 취소: Cancelled, 결과 없음, 다시 시작할 수 있다.
        let scan_id = {
            run_and_collect(&service, tmp.path());
            service.status().last_scan_id.unwrap()
        };
        let dup3 = service.reserve_duplicates(scan_id, MinSize::Kb100).unwrap();
        let id3 = dup3.dup_id;
        assert!(!service.cancel_duplicates(id3 + 1));
        assert!(service.cancel_duplicates(id3));
        let events = Mutex::new(Vec::new());
        run_duplicates_worker(&service, dup3, |e| events.lock().unwrap().push(e));
        assert!(matches!(
            events.into_inner().unwrap().last(),
            Some(DupEvent::Cancelled { .. })
        ));
        assert!(service.duplicate_groups(id3, 0, 10).is_err());

        // 작업이 끝을 알리지 못하고 사라져도 예약을 풀면 다시 시작할 수 있다.
        let dup4 = service.reserve_duplicates(scan_id, MinSize::Kb100).unwrap();
        service.abandon_duplicates(dup4.dup_id);
        drop(dup4);
        assert!(service.reserve_duplicates(scan_id, MinSize::Kb100).is_ok());
    }

    #[test]
    fn release_after_spawn_failure_allows_restart() {
        let service = ScanService::default();
        let first = service.reserve().unwrap();
        service.release(first.scan_id);
        let second = service.reserve().unwrap();
        assert_ne!(
            first.scan_id, second.scan_id,
            "스캔 번호는 다시 쓰지 않는다"
        );
    }

    #[test]
    fn cancel_ignores_other_scan_ids() {
        let service = ScanService::default();
        let running = service.reserve().unwrap();
        assert!(!service.cancel(running.scan_id + 1));
        assert!(!running.cancel.load(Ordering::Relaxed));
        assert!(service.cancel(running.scan_id));
        assert!(running.cancel.load(Ordering::Relaxed));
    }

    #[test]
    fn stale_completion_changes_nothing() {
        let service = ScanService::default();
        let old = service.reserve().unwrap();
        service.release(old.scan_id);
        let current = service.reserve().unwrap();

        let tmp = TempDir::new().unwrap();
        let tree = scan(tmp.path(), &AtomicBool::new(false), |_| {}).unwrap();
        assert!(service.complete(old.scan_id, Ok(tree)).is_none());

        let status = service.status();
        assert_eq!(status.running_scan_id, Some(current.scan_id));
        assert_eq!(status.last_scan_id, None);
    }

    #[test]
    fn worker_stores_result_then_sends_finished() {
        let tmp = TempDir::new().unwrap();
        fs::write(tmp.path().join("a.bin"), [0u8; 12]).unwrap();
        let service = ScanService::default();

        let events = run_and_collect(&service, tmp.path());

        let Some(ScanEvent::Finished { scan_id, summary }) = events.last() else {
            panic!("마지막 이벤트는 Finished여야 한다: {events:?}");
        };
        assert_eq!(summary.total_size, 12);
        assert_eq!(summary.file_count, 1);
        assert!(!summary.partial);

        let status = service.status();
        assert_eq!(
            status.running_scan_id, None,
            "끝나면 다시 시작할 수 있어야 한다"
        );
        assert_eq!(status.last_scan_id, Some(*scan_id));
        assert_eq!(status.last_summary.as_ref(), Some(summary));
    }

    #[test]
    fn failed_scan_keeps_no_result_and_allows_restart() {
        let tmp = TempDir::new().unwrap();
        let service = ScanService::default();

        let events = run_and_collect(&service, &tmp.path().join("missing"));

        let Some(ScanEvent::Failed { error, .. }) = events.last() else {
            panic!("Failed 이벤트가 와야 한다: {events:?}");
        };
        assert_eq!(error.kind, "notFound");
        assert_eq!(service.status().running_scan_id, None);
        assert!(service.reserve().is_ok());
    }

    #[test]
    fn queries_work_only_for_the_current_result() {
        let tmp = TempDir::new().unwrap();
        fs::write(tmp.path().join("a.bin"), [0u8; 3]).unwrap();
        let service = ScanService::default();
        run_and_collect(&service, tmp.path());
        let scan_id = service.status().last_scan_id.unwrap();

        let page = service.children_page(scan_id, None, 0, 10).unwrap();
        assert_eq!(page.total, 1);
        assert!(
            service
                .skipped_page(scan_id, 0, 10)
                .unwrap()
                .items
                .is_empty()
        );
        let map = service.treemap(scan_id, None, 10, 0.01, 2).unwrap();
        assert_eq!(map.items.len(), 1);
        let file = page.items[0].id;
        let row = service.locate_row(scan_id, None, file).unwrap().unwrap();
        assert_eq!((row.row, row.child_id), (0, file));
        assert_eq!(service.locate_row(scan_id, None, ROOT_ID).unwrap(), None);
        assert!(service.reveal_target(scan_id, file).is_ok());
        assert!(service.is_current(scan_id));
        assert_eq!(
            service.children_page(scan_id + 1, None, 0, 10).unwrap_err(),
            QueryError::StaleScan
        );
        assert_eq!(
            service.reveal_target(scan_id, 9999).unwrap_err(),
            RevealError::InvalidNode
        );

        // 새 스캔이 예약되면, 이전 결과가 아직 메모리에 있어도 조회를 거절한다.
        let next = service.reserve().unwrap();
        assert_eq!(
            service.children_page(scan_id, None, 0, 10).unwrap_err(),
            QueryError::StaleScan
        );
        assert_eq!(
            service.skipped_page(scan_id, 0, 10).unwrap_err(),
            QueryError::StaleScan
        );
        assert_eq!(
            service.treemap(scan_id, None, 10, 0.01, 2).unwrap_err(),
            QueryError::StaleScan
        );
        assert_eq!(
            service.locate_row(scan_id, None, 1).unwrap_err(),
            QueryError::StaleScan
        );
        assert_eq!(
            service.reveal_target(scan_id, 1).unwrap_err(),
            RevealError::StaleScan
        );
        assert!(!service.is_current(scan_id));
        service.release(next.scan_id);
    }

    #[test]
    fn new_scan_drops_previous_result() {
        let tmp = TempDir::new().unwrap();
        let service = ScanService::default();
        run_and_collect(&service, tmp.path());
        assert!(service.status().last_scan_id.is_some());

        // 두 번째 스캔이 실패하면 이전 결과도 남지 않는다(시작할 때 이미 버렸으므로).
        run_and_collect(&service, &tmp.path().join("missing"));
        assert_eq!(service.status().last_scan_id, None);
    }

    #[test]
    fn events_serialize_in_the_shape_the_screen_expects() {
        let event = ScanEvent::Progress {
            scan_id: 3,
            files_scanned: 10,
            bytes_scanned: 2048,
            estimated_total_bytes: None,
            current_dir: r"C:\x".into(),
        };
        let json = serde_json::to_value(&event).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "event": "progress",
                "data": {
                    "scanId": 3,
                    "filesScanned": 10,
                    "bytesScanned": 2048,
                    "estimatedTotalBytes": null,
                    "currentDir": r"C:\x"
                }
            })
        );
        let err = serde_json::to_value(StartError::AlreadyRunning).unwrap();
        assert_eq!(err, serde_json::json!({ "kind": "alreadyRunning" }));
    }
}
