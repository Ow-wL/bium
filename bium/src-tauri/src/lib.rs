// 7단계(백그라운드 스캔, Tauri 명령)에서 연결하기 전까지는 테스트에서만 쓰인다.
#[allow(dead_code)]
mod scan;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        // 파일 탐색기에서 열기(F-VIZ-6)에 쓸 예정이다.
        .plugin(tauri_plugin_opener::init())
        // 화면이 Windows 표시 언어를 읽는 데 쓴다(F-COM-1).
        .plugin(tauri_plugin_os::init())
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
