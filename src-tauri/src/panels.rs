//! Panels in windows of their own, for another screen. Each loads the same
//! page as the main window, which shows only the panel its label names.
//! Closing the window puts the panel back. The preview's window is its own
//! kind (see [`crate::preview`]), as the picture has to move with it.

use tauri::{AppHandle, Emitter, Manager};

struct Panel {
    label: &'static str,
    title: &'static str,
    size: (f64, f64),
    least: (f64, f64),
}

const PANELS: [Panel; 5] = [
    Panel { label: "timeline", title: "Montague Timeline", size: (1280.0, 420.0), least: (560.0, 220.0) },
    Panel { label: "inspector", title: "Montague Inspector", size: (360.0, 720.0), least: (280.0, 320.0) },
    Panel { label: "media", title: "Montague Media", size: (340.0, 640.0), least: (260.0, 280.0) },
    Panel { label: "script", title: "Montague Script", size: (1180.0, 780.0), least: (860.0, 420.0) },
    Panel { label: "agent", title: "Montague Agent", size: (420.0, 720.0), least: (320.0, 360.0) },
];

pub fn labels() -> impl Iterator<Item = &'static str> {
    PANELS.iter().map(|p| p.label)
}

/// The windows that take the menu's edits themselves when they are in
/// front; for any other the main window does.
pub fn takes_edits(label: &str) -> bool {
    label != "agent" && labels().any(|l| l == label)
}

/// Tells every window which panels are in windows of their own. `gone` is
/// one that is closing, which may still be listed.
fn publish(app: &AppHandle, gone: Option<&str>) {
    let open: Vec<_> = labels().filter(|l| Some(*l) != gone && app.get_webview_window(l).is_some()).collect();
    let _ = app.emit("panels://changed", open);
}

/// A panel's window has gone.
pub fn closed(app: &AppHandle, label: &str) {
    publish(app, Some(label));
    crate::voice::window_closed(app, label);
}

/// Opens `panel` in a window of its own, or brings that forward. Every
/// window hears `panels://changed` when one opens or closes.
#[tauri::command]
pub fn panel_open(app: AppHandle, panel: String) -> Result<(), String> {
    let panel = PANELS.iter().find(|p| p.label == panel).ok_or_else(|| format!("there is no panel {panel}"))?;
    if let Some(window) = app.get_webview_window(panel.label) {
        let _ = window.unminimize();
        return window.set_focus().map_err(|e| e.to_string());
    }
    let window = tauri::WebviewWindowBuilder::new(&app, panel.label, tauri::WebviewUrl::default())
        .title(panel.title)
        .inner_size(panel.size.0, panel.size.1)
        .min_inner_size(panel.least.0, panel.least.1);
    // The panel's own heading is the title bar, as in the main window.
    #[cfg(target_os = "macos")]
    let window = window
        .title_bar_style(tauri::TitleBarStyle::Overlay)
        .hidden_title(true)
        .traffic_light_position(tauri::LogicalPosition::new(14.0, 18.0));
    window.build().map_err(|e| e.to_string())?;
    publish(&app, None);
    Ok(())
}

/// Closes `panel`'s window, which puts it back in the main one.
#[tauri::command]
pub fn panel_close(app: AppHandle, panel: String) -> Result<(), String> {
    match app.get_webview_window(&panel) {
        Some(window) if labels().any(|l| l == panel) => window.close().map_err(|e| e.to_string()),
        _ => Ok(()),
    }
}

/// The panels in windows of their own, for a page that is starting: some
/// may have been opened again before it loaded.
#[tauri::command]
pub fn panels_open(app: AppHandle) -> Vec<&'static str> {
    labels().filter(|l| app.get_webview_window(l).is_some()).collect()
}
