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
