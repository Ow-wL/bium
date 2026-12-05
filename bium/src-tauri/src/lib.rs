mod commands;
mod scan;

/// 성능 측정 도구용. `--features bench`일 때만 존재하며 앱에는 포함되지 않는다.
#[cfg(feature = "bench")]
#[doc(hidden)]
pub use scan::bench;

use scan::service::ScanService;
use std::sync::Arc;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        // 파일 탐색기에서 열기(F-VIZ-6)에 쓸 예정이다.
        .plugin(tauri_plugin_opener::init())
        // 화면이 Windows 표시 언어를 읽는 데 쓴다(F-COM-1).
        .plugin(tauri_plugin_os::init())
        // 스캔할 폴더 선택 창(F-SCAN-1).
        .plugin(tauri_plugin_dialog::init())
        // 명령들이 함께 쓰는 스캔 관리자. 작업 스레드로 넘기기 위해 Arc로 감싼다.
        .manage(Arc::new(ScanService::default()))
        .invoke_handler(tauri::generate_handler![
            commands::start_scan,
            commands::cancel_scan,
            commands::get_scan_status,
            commands::get_children,
            commands::get_skipped,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
