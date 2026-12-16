pub mod adapter;
mod agents;
pub mod export;
pub mod index;
pub mod mcp;
pub mod preview;
pub mod project;
pub mod proxy;
mod recovery;
mod speech;
mod workspace;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .on_window_event(|window, event| {
            // Back in front: the badge has done its job.
            if let tauri::WindowEvent::Focused(true) = event {
                let _ = window.set_badge_count(None);
            }
        })
        .menu(workspace::menu)
        .on_menu_event(|app, event| workspace::on_menu_event(app, event.id().as_ref()))
        .setup(|app| {
            preview::setup(app.handle())?;
            speech::setup(app.handle())?;
            workspace::setup(app.handle())?;
            recovery::setup(app.handle())?;
            agents::setup(app.handle())?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            preview::preview_set_rect,
            preview::preview_play,
            preview::preview_pause,
            preview::preview_seek,
            preview::preview_set_loop,
            preview::preview_set_volume,
            workspace::project_snapshot,
            workspace::project_new,
            workspace::project_open,
            workspace::project_save,
            workspace::project_import,
            workspace::project_edit,
            workspace::project_undo,
            workspace::project_redo,
            workspace::project_export,
            workspace::export_cancel,
            workspace::proxy_statuses,
            workspace::proxy_set_enabled,
            agents::agent_connection,
            agents::changeset_apply,
            agents::changeset_reject,
            agents::agent_start,
            agents::agent_stop,
            agents::agent_new_conversation,
            speech::transcript_statuses,
            speech::transcript_get,
            speech::speech_models,
            speech::speech_model_use,
            speech::speech_model_download,
            speech::speech_model_cancel,
            recovery::recovery_list,
            recovery::recovery_restore,
            recovery::recovery_discard,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                if let Some(agents) = tauri::Manager::try_state::<agents::Agents>(app) {
                    agents::stop(&agents);
                }
                if let Some(exports) = tauri::Manager::try_state::<workspace::Exports>(app) {
                    exports.stop();
                }
                if let Some(recoveries) = tauri::Manager::try_state::<recovery::Recoveries>(app) {
                    recovery::clear(&recoveries);
                }
            }
        });
}
