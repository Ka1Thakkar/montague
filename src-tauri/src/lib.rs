pub mod preview;
pub mod project;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            preview::setup(app.handle())?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            preview::preview_set_rect,
            preview::preview_open,
            preview::preview_play,
            preview::preview_pause,
            preview::preview_seek,
            preview::preview_set_volume,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
