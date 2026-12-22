//! Remembers where the windows are for each arrangement of displays (see
//! [`crate::layout`]) and puts them back: at startup, and whenever displays
//! are plugged in or unplugged. Windows moving, resizing, opening or closing
//! mark the layout as changed; a background thread saves it a moment later
//! and watches for the displays changing.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use tauri::{AppHandle, Manager, Monitor, PhysicalPosition, PhysicalSize, WebviewWindow};

use crate::layout::{self, Layout, Layouts, Place, Rect, Screen};
use crate::panels;
use crate::preview::PREVIEW_WINDOW;

/// The windows whose places are remembered.
fn windows() -> impl Iterator<Item = &'static str> {
    ["main", PREVIEW_WINDOW].into_iter().chain(panels::labels())
}

/// How often to save changes and look for display changes.
const TICK: Duration = Duration::from_millis(500);

pub struct WindowLayouts {
    file: PathBuf,
    state: Mutex<State>,
}

struct State {
    layouts: Layouts,
    /// The arrangement of displays the windows were last put on.
    arrangement: String,
    /// A window moved, resized, opened or closed since the last save.
    changed: bool,
    /// Montague is closing, so windows going doesn't mean they were closed.
    quitting: bool,
}

impl WindowLayouts {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// A window moved, resized, opened or closed.
pub fn changed(app: &AppHandle, label: &str) {
    if windows().any(|l| l == label)
        && let Some(layouts) = app.try_state::<WindowLayouts>()
    {
        layouts.lock().changed = true;
    }
}

/// The main window is going, and the others with it: keep the layout as it
/// was before they went.
pub fn quitting(app: &AppHandle) {
    if let Some(layouts) = app.try_state::<WindowLayouts>() {
        layouts.lock().quitting = true;
    }
}

pub fn setup(app: &AppHandle) -> Result<(), String> {
    let file = app.path().app_config_dir().map_err(|e| e.to_string())?.join("window-layouts.json");
    let layouts = std::fs::read_to_string(&file).map(|s| Layouts::parse(&s)).unwrap_or_default();
    let (screens, primary) = screens(app)?;
    if let Some(layout) = layouts.recall(&screens, primary.as_ref()) {
        apply(app, &layout);
    }
    let arrangement = layout::arrangement(&screens);
    app.manage(WindowLayouts { file, state: Mutex::new(State { layouts, arrangement, changed: false, quitting: false }) });

    let app = app.clone();
    std::thread::Builder::new()
        .name("montague-window-layouts".into())
        .spawn(move || {
            loop {
                std::thread::sleep(TICK);
                if let Err(e) = tick(&app) {
                    eprintln!("[windows] {e}");
                }
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Puts the windows back when the displays change, and otherwise saves the
/// layout if it changed.
fn tick(app: &AppHandle) -> Result<(), String> {
    let layouts = app.state::<WindowLayouts>();
    if layouts.lock().quitting {
        return Ok(());
    }
    let (screens, primary) = screens(app)?;
    let arrangement = layout::arrangement(&screens);
    let mut state = layouts.lock();
    if arrangement != state.arrangement {
        // The windows that moved because a display went are still marked as
        // changed, so the next tick saves where they ended up.
        state.arrangement = arrangement;
        let recalled = state.layouts.recall(&screens, primary.as_ref());
        drop(state);
        match recalled {
            Some(layout) => apply(app, &layout),
            None => rescue(app, &screens, primary.as_ref()),
        }
        return Ok(());
    }
    if !std::mem::take(&mut state.changed) {
        return Ok(());
    }
    let before = state.layouts.get(&arrangement).cloned().unwrap_or_default();
    drop(state);
    // Reading windows runs on the main thread, so not with the state locked.
    let now = capture(app, &before);
    let mut state = layouts.lock();
    if state.quitting || state.arrangement != arrangement {
        return Ok(());
    }
    state.layouts.remember(arrangement, now);
    let json = state.layouts.to_json();
    drop(state);
    write(&layouts.file, &json)
}

/// Saves by writing a new file and moving it into place, so a crash midway
/// leaves the old one.
fn write(file: &std::path::Path, json: &str) -> Result<(), String> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let partial = file.with_extension("json.partial");
    std::fs::write(&partial, json).map_err(|e| e.to_string())?;
    std::fs::rename(&partial, file).map_err(|e| e.to_string())
}

fn screen(i: usize, m: &Monitor) -> Screen {
    let (at, size) = (m.position(), m.size());
    Screen {
        name: m.name().cloned().unwrap_or_else(|| format!("Display {}", i + 1)),
        rect: Rect { x: at.x, y: at.y, width: size.width, height: size.height },
    }
}

fn screens(app: &AppHandle) -> Result<(Vec<Screen>, Option<Screen>), String> {
    let monitors = app.available_monitors().map_err(|e| e.to_string())?;
    let screens: Vec<Screen> = monitors.iter().enumerate().map(|(i, m)| screen(i, m)).collect();
    let primary = app.primary_monitor().ok().flatten().and_then(|p| {
        let at = p.position();
        screens.iter().find(|s| s.rect.x == at.x && s.rect.y == at.y).cloned()
    });
    Ok((screens, primary))
}

/// Where each open window is now. A window whose place can't be read (a
/// minimised one, say) keeps the place it had in `before`.
fn capture(app: &AppHandle, before: &Layout) -> Layout {
    let mut layout = Layout::new();
    for label in windows() {
        let Some(window) = app.get_webview_window(label) else { continue };
        let place = observe(&window, before.get(label)).or_else(|| before.get(label).cloned());
        if let Some(place) = place {
            layout.insert(label.to_string(), place);
        }
    }
    layout
}

fn observe(window: &WebviewWindow, before: Option<&Place>) -> Option<Place> {
    if window.is_minimized().unwrap_or(false) {
        return None;
    }
    // Wayland doesn't say where windows are; their size still counts.
    let at = window.outer_position().unwrap_or_default();
    let size = window.inner_size().ok()?;
    let rect = Rect { x: at.x, y: at.y, width: size.width, height: size.height };
    let fullscreen_on = if window.is_fullscreen().unwrap_or(false) {
        window.current_monitor().ok().flatten().and_then(|m| m.name().cloned())
    } else {
        None
    };
    Some(Place::observed(before, rect, window.is_maximized().unwrap_or(false), fullscreen_on))
}

/// Opens, places and closes the windows as `layout` has them.
fn apply(app: &AppHandle, layout: &Layout) {
    for label in windows() {
        let window = app.get_webview_window(label);
        let Some(place) = layout.get(label) else {
            if label != "main"
                && let Some(window) = window
            {
                let _ = window.close();
            }
            continue;
        };
        let window = match window {
            Some(w) => Some(w),
            None => {
                let opened = match label {
                    PREVIEW_WINDOW => crate::preview::preview_detach(app.clone()),
                    "main" => Ok(()),
                    panel => panels::panel_open(app.clone(), panel.into()),
                };
                if let Err(e) = opened {
                    eprintln!("[windows] couldn't open {label}: {e}");
                }
                app.get_webview_window(label)
            }
        };
        if let Some(window) = window
            && let Err(e) = put(app, &window, place)
        {
            eprintln!("[windows] couldn't place {label}: {e}");
        }
    }
}

fn put(app: &AppHandle, window: &WebviewWindow, place: &Place) -> Result<(), String> {
    let e = |e: tauri::Error| e.to_string();
    if window.is_fullscreen().unwrap_or(false) && place.fullscreen_on.is_none() {
        window.set_fullscreen(false).map_err(e)?;
    }
    if window.is_maximized().unwrap_or(false) && !place.maximized {
        window.unmaximize().map_err(e)?;
    }
    let r = place.rect;
    // Wayland doesn't let apps place windows; the size still applies.
    let _ = window.set_position(PhysicalPosition::new(r.x, r.y));
    window.set_size(PhysicalSize::new(r.width, r.height)).map_err(e)?;
    if place.maximized {
        window.maximize().map_err(e)?;
    }
    if let Some(name) = &place.fullscreen_on {
        let monitors = app.available_monitors().map_err(e)?;
        if let Some(monitor) = monitors.iter().find(|m| m.name() == Some(name)) {
            crate::preview::fullscreen_on(window, monitor)?;
        }
    }
    Ok(())
}

/// For displays with no layout and nothing remembered at all: brings any
/// window whose title bar is on no display back onto one.
fn rescue(app: &AppHandle, screens: &[Screen], primary: Option<&Screen>) {
    for label in windows() {
        let Some(window) = app.get_webview_window(label) else { continue };
        if window.is_fullscreen().unwrap_or(false) || window.is_minimized().unwrap_or(false) {
            continue;
        }
        let Some(now) = observe(&window, None) else { continue };
        let fitted = layout::fit(&now, screens, primary);
        if fitted != now
            && let Err(e) = put(app, &window, &fitted)
        {
            eprintln!("[windows] couldn't place {label}: {e}");
        }
    }
}
