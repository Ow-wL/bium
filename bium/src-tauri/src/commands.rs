//! 화면(JS)에서 `invoke`로 부르는 Tauri 명령. 실제 일은 `scan::service`가 하고, 여기는 연결만 한다.
//!
//! 이 명령들은 `async`가 아니어서 메인 스레드에서 실행된다. 그래서 오래 걸리는 일은 하지 않고,
//! 스캔은 전용 스레드를 만들어 넘긴 뒤 바로 돌아온다.

use crate::scan::service::{self, ScanEvent, ScanId, ScanService, ScanStatus, StartError};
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

/// 화면이 다시 뜰 때(새로고침 등) 실행 중인 스캔과 마지막 결과를 알아낸다.
#[tauri::command]
pub fn get_scan_status(service: State<'_, Arc<ScanService>>) -> ScanStatus {
    service.status()
}
