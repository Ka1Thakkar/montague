pub mod acp;
pub mod adapter;
pub mod align;
pub mod clip_art;
mod agents;
mod beats;
pub mod connections;
mod conversations;
pub mod export;
pub mod follow;
pub mod fonts;
pub mod index;
mod layout;
pub mod lufs;
pub mod mcp;
mod panels;
pub mod preview;
pub mod project;
pub mod proxy;
mod recovery;
pub mod screen;
pub mod script;
mod scripts;
mod speech;
mod subtitles;
pub mod thumbnail;
pub mod voice;
mod windows;
mod workspace;

use tauri::Manager;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .on_window_event(|window, event| match event {
            // Back in front: the badge has done its job.
            tauri::WindowEvent::Focused(true) => {
                let _ = window.set_badge_count(None);
            }
            tauri::WindowEvent::Moved(_) | tauri::WindowEvent::Resized(_) => {
                windows::changed(window.app_handle(), window.label());
            }
            tauri::WindowEvent::Destroyed => match window.label() {
                // The others go with it, so Montague quits.
                "main" => {
                    windows::quitting(window.app_handle());
                    for label in panels::labels().chain([preview::PREVIEW_WINDOW]) {
                        if let Some(other) = window.app_handle().get_webview_window(label) {
                            let _ = other.destroy();
                        }
                    }
                }
                preview::PREVIEW_WINDOW if window.app_handle().get_webview_window("main").is_some() => {
                    windows::changed(window.app_handle(), window.label());
                    if let Err(e) = preview::host_in(window.app_handle(), "main") {
                        eprintln!("[preview] {e}");
                    }
                }
                label if panels::labels().any(|l| l == label) => {
                    windows::changed(window.app_handle(), label);
                    panels::closed(window.app_handle(), label);
                }
                _ => {}
            },
            _ => {}
        })
        .menu(workspace::menu)
        .on_menu_event(|app, event| match event.id().as_ref() {
            // Of the item in the menu bar while the screen is recorded.
            "screen_stop" => screen::screen_stop(app.clone()),
            "screen_discard" => screen::discard(app),
            id => workspace::on_menu_event(app, id),
        })
        .setup(|app| {
            preview::setup(app.handle())?;
            speech::setup(app.handle())?;
            clip_art::setup(app.handle())?;
            fonts::setup(app.handle())?;
            workspace::setup(app.handle())?;
            recovery::setup(app.handle())?;
            connections::setup(app.handle())?;
            agents::setup(app.handle())?;
            windows::setup(app.handle())?;
            app.manage(follow::Following::default());
            app.manage(voice::Voice::default());
            app.manage(screen::Recorder::default());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            preview::preview_set_rect,
            preview::preview_detach,
            preview::preview_host_here,
            preview::preview_host,
            preview::preview_attach,
            preview::preview_displays,
            preview::preview_fullscreen,
            panels::panel_open,
            panels::panel_close,
            panels::panels_open,
            preview::preview_play,
            preview::preview_shuttle,
            preview::preview_set_speed,
            preview::preview_set_view,
            preview::preview_pause,
            preview::preview_seek,
            preview::preview_set_loop,
            preview::preview_set_volume,
            preview::preview_try_placement,
            preview::preview_try_grade,
            preview::preview_try_zooms,
            preview::preview_try_mount,
            preview::preview_try_cursor,
            preview::lut::lut_check,
            preview::cutout::cut_out_finds,
            preview::title_fonts,
            fonts::fonts_added,
            fonts::fonts_add,
            fonts::fonts_remove,
            fonts::fonts_file,
            fonts::fonts_keep,
            preview::title_size,
            preview::card_place,
            workspace::project_snapshot,
            workspace::project_play,
            workspace::timeline_open,
            workspace::short_make,
            workspace::project_new,
            workspace::project_open,
            workspace::project_save,
            workspace::project_import,
            workspace::media_missing,
            workspace::media_found,
            workspace::media_relink,
            workspace::project_edit,
            subtitles::subtitles_status,
            subtitles::subtitles_update,
            subtitles::subtitles_colour_words,
            subtitles::subtitle_split,
            follow::framing_follow,
            follow::framing_follow_stop,
            beats::card_time,
            voice::voice_inputs,
            voice::voice_open,
            voice::voice_close,
            voice::voice_start,
            voice::voice_stop,
            screen::screen_recordable,
            screen::screen_record,
            screen::screen_cancel,
            screen::screen_stop,
            screen::clicks::screen_clicks,
            screen::clicks::zoom_on_clicks,
            workspace::project_undo,
            workspace::project_redo,
            workspace::project_export,
            workspace::shorts_export,
            thumbnail::thumbnail_picture,
            thumbnail::thumbnail_export,
            workspace::export_formats,
            workspace::export_cancel,
            clip_art::clip_waveform,
            clip_art::clip_picture,
            clip_art::timeline_picture,
            workspace::proxy_statuses,
            workspace::proxy_set_enabled,
            scripts::script_parse,
            scripts::script_pace,
            scripts::script_new,
            scripts::script_type,
            scripts::script_rename,
            scripts::script_remove,
            scripts::script_import,
            scripts::script_export,
            agents::agent_connection,
            connections::agent_connections,
            connections::agent_connection_save,
            connections::agent_connection_remove,
            connections::agent_choose,
            agents::changeset_apply,
            agents::changeset_reject,
            agents::changeset_preview,
            agents::agent_start,
            agents::agent_stop,
            agents::agent_new_conversation,
            agents::agent_log,
            agents::agent_conversations,
            agents::agent_close_conversation,
            speech::transcript_statuses,
            speech::transcript_get,
            speech::transcript_search,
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
                screen::quitting(app);
                if let Some(agents) = app.try_state::<agents::Agents>() {
                    agents::stop(&agents);
                }
                if let Some(exports) = app.try_state::<workspace::Exports>() {
                    exports.stop();
                }
                if let Some(recoveries) = app.try_state::<recovery::Recoveries>() {
                    recovery::clear(&recoveries);
                }
            }
        });
}
