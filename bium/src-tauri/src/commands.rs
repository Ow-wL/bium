//! 화면(JS)에서 `invoke`로 부르는 Tauri 명령. 실제 일은 `scan::service`가 하고, 여기는 연결만 한다.
//!
//! 이 명령들은 `async`가 아니어서 메인 스레드에서 실행된다. 그래서 오래 걸리는 일은 하지 않고,
//! 스캔은 전용 스레드를 만들어 넘긴 뒤 바로 돌아온다.

use crate::scan::NodeId;
use crate::scan::service::{self, ScanEvent, ScanId, ScanService, ScanStatus, StartError};
use crate::scan::view::{ChildrenPage, QueryError, SkippedPage};
use std::path::PathBuf;
use std::sync::Arc;
use tauri::State;
use tauri::ipc::Channel;

/// 스캔을 시작하고 스캔 번호를 돌려준다. 진행·완료·실패는 `on_event` 채널로 온다.
/// 경로 검사(없음, 폴더 아님, 링크 등)도 작업 스레드에서 하며 결과는 `Failed` 이벤트로 온다.
#[tauri::command]
pub fn start_scan(
    path: String,
    on_event: Channel<ScanEvent>,
    service: State<'_, Arc<ScanService>>,
) -> Result<ScanId, StartError> {
    let reservation = service.reserve()?;
    let scan_id = reservation.scan_id;

    // 스레드로 옮겨 갈 수 있게 Arc를 복제한다(참조 횟수만 늘고 서비스는 하나다).
    let worker_service = Arc::clone(service.inner());
    let spawned = std::thread::Builder::new()
        .name("bium-scan".into())
        .spawn(move || {
            service::run_worker(&worker_service, reservation, PathBuf::from(path), |event| {
                // 화면이 새로고침되어 받을 곳이 없으면 실패한다. 스캔은 계속한다.
                let _ = on_event.send(event);
            });
        });

    if spawned.is_err() {
        service.release(scan_id);
        return Err(StartError::SpawnFailed);
    }
    Ok(scan_id)
}

/// 실행 중인 스캔에 취소 신호를 보낸다. 번호가 다르면 아무것도 하지 않고 `false`.
/// 실제로 멈추면 `Finished`(cancelled = true) 이벤트가 온다.
#[tauri::command]
pub fn cancel_scan(scan_id: ScanId, service: State<'_, Arc<ScanService>>) -> bool {
    service.cancel(scan_id)
}

/// 폴더의 바로 아래 항목을 크기순으로 `offset`부터 최대 `limit`개(상한 500) 돌려준다.
/// `node_id`가 없으면 루트. 다른 스캔의 번호면 `staleScan` 오류.
#[tauri::command]
pub fn get_children(
    scan_id: ScanId,
    node_id: Option<NodeId>,
    offset: u32,
    limit: u32,
    service: State<'_, Arc<ScanService>>,
) -> Result<ChildrenPage, QueryError> {
    service.children_page(scan_id, node_id, offset, limit)
}

/// 읽지 못하고 건너뛴 항목을 이유와 함께 돌려준다(F-SCAN-5).
#[tauri::command]
pub fn get_skipped(
    scan_id: ScanId,
    offset: u32,
    limit: u32,
    service: State<'_, Arc<ScanService>>,
) -> Result<SkippedPage, QueryError> {
    service.skipped_page(scan_id, offset, limit)
}

/// 화면이 다시 뜰 때(새로고침 등) 실행 중인 스캔과 마지막 결과를 알아낸다.
#[tauri::command]
pub fn get_scan_status(service: State<'_, Arc<ScanService>>) -> ScanStatus {
    service.status()
}
