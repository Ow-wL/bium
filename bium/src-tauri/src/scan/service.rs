//! 백그라운드 스캔 관리(F-SCAN-2). 한 번에 스캔 하나만 돌리고, 마지막 결과 하나만 메모리에 둔다.
//!
//! Tauri에 의존하지 않는다. 화면으로 보내는 일은 `send` 클로저로 받아서,
//! 실제 앱에서는 Tauri Channel로, 테스트에서는 Vec에 모으는 식으로 바꿔 끼운다.

use super::locations::{LocationReport, Measured};
use super::recommend::{self, AgePeriod, RecList};
use super::reveal::{RevealError, RevealTarget};
use super::system_paths::SystemDirs;
use super::treemap::{self, Treemap};
use super::view::{self, ChildrenPage, QueryError, RowLocation, SkippedPage};
use super::{NodeId, ROOT_ID, ScanError, ScanTree, scan, volume};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::SystemTime;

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

/// 화면이 새로고침된 뒤 현재 상태를 다시 알아낼 때 쓴다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanStatus {
    pub running_scan_id: Option<ScanId>,
    pub last_scan_id: Option<ScanId>,
    pub last_summary: Option<ScanSummary>,
}

/// 스캔 시작이 허락됐을 때 받는 것. 작업 스레드로 옮겨 간다.
#[derive(Debug)]
pub struct Reservation {
    pub scan_id: ScanId,
    pub cancel: Arc<AtomicBool>,
}

struct Running {
    scan_id: ScanId,
    cancel: Arc<AtomicBool>,
}

struct Completed {
    scan_id: ScanId,
    tree: ScanTree,
    summary: ScanSummary,
}

#[derive(Default)]
struct Inner {
    next_scan_id: ScanId,
    running: Option<Running>,
    last: Option<Completed>,
    /// 위치 측정(F-REC-3). 본 스캔과 번호를 따로 쓴다. 측정 중에도 본 스캔 결과는 그대로 조회할 수 있다.
    next_measure_id: u64,
    measuring: Option<Running>,
    /// 마지막 측정의 번호와 임시 파일 목록의 실제 경로(탐색기에서 보기용).
    temp_paths: Option<(u64, Vec<PathBuf>)>,
}

/// Tauri의 managed state로 등록되는 스캔 관리자.
/// 여러 명령(시작, 취소, 상태)이 동시에 부를 수 있으므로 상태를 `Mutex`로 감싼다.
#[derive(Default)]
pub struct ScanService {
    inner: Mutex<Inner>,
    /// 주의 표시에 쓰는 시스템 폴더 위치. 처음 쓸 때 한 번만 읽는다(잠금 밖에서).
    system_dirs: OnceLock<SystemDirs>,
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
        if inner.running.is_some() {
            return Err(StartError::AlreadyRunning);
        }
        // 위치 측정과 본 스캔이 함께 디스크를 읽지 않게, 새 스캔이 먼저다. 측정은 곧 멈추고 결과는 버려진다.
        if let Some(measuring) = inner.measuring.take() {
            measuring.cancel.store(true, Ordering::Relaxed);
        }
        inner.next_scan_id += 1;
        let scan_id = inner.next_scan_id;
        let cancel = Arc::new(AtomicBool::new(false));
        inner.running = Some(Running {
            scan_id,
            cancel: Arc::clone(&cancel),
        });
        Ok(Reservation { scan_id, cancel })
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
        self.with_result(scan_id, |tree| {
            view::children_page(tree, scan_id, node_id.unwrap_or(ROOT_ID), offset, limit)
        })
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
        self.with_result(scan_id, |tree| {
            Ok(recommend::large_files(tree, scan_id, limit, dirs))
        })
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
        self.with_result(scan_id, |tree| {
            Ok(recommend::old_files(
                tree, scan_id, now, period, min_size, limit, dirs,
            ))
        })
    }

    fn system_dirs(&self) -> &SystemDirs {
        self.system_dirs.get_or_init(SystemDirs::current)
    }

    /// 위치 측정 하나를 예약한다. `scan_id`는 측정을 요청한 결과 화면의 스캔 번호다.
    /// 그 결과가 이제 현재 결과가 아니면(새 스캔) 거절해, 이전 화면의 요청이 새 화면에 섞이지 않게 한다.
    /// 본 스캔 중이거나 이미 측정 중이어도 거절한다.
    pub fn reserve_measure(&self, scan_id: ScanId) -> Result<Reservation, MeasureError> {
        let mut inner = self.lock();
        if inner.running.is_some() || inner.measuring.is_some() {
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
        })
    }

    /// 측정이 끝나면 임시 파일 경로를 남기고 보고서를 돌려준다.
    /// 그사이 취소됐거나(새 스캔 시작 포함) 다른 측정으로 바뀌었으면 `None`(결과를 버린다).
    pub fn finish_measure(&self, measure_id: u64, measured: Measured) -> Option<LocationReport> {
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
        inner.temp_paths = Some((measure_id, measured.temp_paths));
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
        match &inner.temp_paths {
            Some((id, paths)) if *id == measure_id => paths.get(index as usize).cloned(),
            _ => None,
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
        if inner.running.is_some() {
            return Err(QueryError::StaleScan);
        }
        match &inner.last {
            Some(completed) if completed.scan_id == scan_id => f(&completed.tree),
            _ => Err(QueryError::StaleScan),
        }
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
            temp_paths: vec![PathBuf::from(r"C:\t\a.tmp")],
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

        // 새 스캔을 예약하면 진행 중인 측정은 취소되고 그 결과는 버려진다.
        let m2 = service.reserve_measure(scan_id).unwrap();
        let scan = service.reserve().unwrap();
        assert!(m2.cancel.load(Ordering::Relaxed));
        assert!(
            service
                .finish_measure(m2.scan_id, measured(m2.scan_id))
                .is_none()
        );
        // 본 스캔 중에는 측정을 시작하지 않는다.
        assert_eq!(
            service.reserve_measure(scan_id).unwrap_err(),
            MeasureError::AlreadyRunning
        );
        service.release(scan.scan_id);

        // 작업이 끝을 알리지 못하고 사라져도(패닉) 예약을 풀면 다시 측정할 수 있다.
        let m3 = service.reserve_measure(scan_id).unwrap();
        service.abandon_measure(m3.scan_id + 1);
        assert!(service.reserve_measure(scan_id).is_err());
        service.abandon_measure(m3.scan_id);
        assert!(service.reserve_measure(scan_id).is_ok());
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
