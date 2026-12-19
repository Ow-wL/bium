mod commands;
mod delete;
mod programs;
mod scan;
mod settings;

/// 성능 측정 도구용. `--features bench`일 때만 존재하며 앱에는 포함되지 않는다.
#[cfg(feature = "bench")]
#[doc(hidden)]
pub use scan::bench;

use scan::service::ScanService;
use settings::SettingsStore;
use std::sync::Arc;
use tauri::{Emitter, Manager, WindowEvent};

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        // 파일 탐색기에서 위치 보기(F-VIZ-6). Rust 명령(reveal_item)에서만 부르고 웹뷰에는 권한을 열지 않는다.
        .plugin(tauri_plugin_opener::init())
        // 화면이 Windows 표시 언어를 읽는 데 쓴다(F-COM-1).
        .plugin(tauri_plugin_os::init())
        // 스캔할 폴더 선택 창(F-SCAN-1).
        .plugin(tauri_plugin_dialog::init())
        // 명령들이 함께 쓰는 스캔 관리자. 작업 스레드로 넘기기 위해 Arc로 감싼다.
        .manage(Arc::new(ScanService::default()))
        // 설치된 프로그램 목록(v0.7). 마지막 목록을 세대 번호와 함께 들고 있다.
        .manage(Arc::new(programs::ProgramService::default()))
        .setup(|app| {
            // 앱 안 자동 업데이트(v0.1.2). 확인·설치는 화면(features/update)이 플러그인 API로 한다.
            // 설치 파일의 서명은 tauri.conf.json의 공개 키로 검증한다.
            #[cfg(desktop)]
            app.handle()
                .plugin(tauri_plugin_updater::Builder::new().build())?;

            // 설정 파일: %LOCALAPPDATA%\<identifier>\settings.json. 화면(WebView) 데이터와 같은 폴더라
            // 설치 폴더 밖에 폴더를 하나만 만든다는 원칙(SPEC 6장)을 지킨다.
            // app_config_dir()는 %APPDATA%(Roaming)라 폴더가 하나 더 생겨서 쓰지 않는다.
            // 폴더를 못 찾으면 기본값으로 동작한다.
            let path = app
                .path()
                .app_local_data_dir()
                .map(|dir| dir.join("settings.json"))
                .ok();
            app.manage(SettingsStore::load(path));

            // 목록 행의 삭제 표시(설계 8장)에 쓰는 보호 규칙은 설정 폴더도 보호한다. 폴더를 알려 주고,
            // 처음 목록을 열 때 기다리지 않게 미리 읽어 둔다(디스크·레지스트리를 읽는다).
            if let Ok(dir) = app.path().app_local_data_dir() {
                let service = Arc::clone(app.state::<Arc<ScanService>>().inner());
                service.set_app_dir(dir);
                std::thread::spawn(move || {
                    let _ = service.mark_rules();
                });
            }

            // 창은 숨긴 채 시작하고 화면(main.tsx)이 첫 화면을 그린 뒤 보여 준다(테마 깜빡임 방지).
            // 화면 코드가 실패해 그 호출이 오지 않아도 창이 영영 안 뜨는 일이 없게, 잠시 뒤 여기서 보여 준다.
            if let Some(window) = app.get_webview_window("main") {
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(5));
                    if !window.is_visible().unwrap_or(true) {
                        let _ = window.show();
                    }
                });
            }
            Ok(())
        })
        // 휴지통으로 옮기는 중에는 창 닫기를 막고 화면에 알린다(설계 8.1). 그래도 닫으려면 화면의 "지금 닫기".
        // 제거 프로그램이 실행 중일 때는 처음 한 번만 멈추고 알린다(v0.7 설계 6장): 제거 프로그램은 계속 돌고 결과는
        // 다음 시작 때 "확인 필요"로 남는다는 안내를 본 뒤, 화면의 "지금 닫기"나 닫기를 한 번 더 누르면 닫힌다.
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                if window.state::<Arc<ScanService>>().hold_close() {
                    api.prevent_close();
                    let _ = window.emit("delete-close-blocked", ());
                } else if window.state::<Arc<programs::ProgramService>>().hold_close() {
                    api.prevent_close();
                    let _ = window.emit("uninstall-close-blocked", ());
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::start_scan,
            commands::cancel_scan,
            commands::get_scan_status,
            commands::get_children,
            commands::get_skipped,
            commands::get_treemap,
            commands::locate_row,
            commands::reveal_item,
            commands::get_large_files,
            commands::get_old_files,
            commands::measure_locations,
            commands::reveal_temp_file,
            commands::open_location,
            commands::start_duplicates,
            commands::cancel_duplicates,
            commands::get_duplicate_groups,
            commands::get_duplicate_files,
            commands::get_duplicate_status,
            commands::delete_prepare,
            commands::delete_prepare_duplicates,
            commands::delete_execute,
            commands::delete_cancel,
            commands::get_delete_log_status,
            commands::open_delete_log,
            commands::get_settings,
            commands::set_settings,
            commands::programs_list,
            commands::programs_prepare,
            commands::programs_open_settings,
            commands::programs_run,
            commands::programs_recheck,
            commands::programs_stop_waiting,
            commands::programs_log_status,
            commands::programs_reserve_update,
            commands::programs_release_update,
            commands::programs_open_log,
            commands::programs_take_recovered,
            commands::residue_jobs,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
