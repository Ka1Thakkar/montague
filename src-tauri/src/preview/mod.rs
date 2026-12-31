//! The preview: decode with FFmpeg, draw with wgpu, and show the picture
//! beneath the transparent webview, through a hole the UI leaves for it.
//! On macOS that is a native view under the webview (`macos.rs`); on Linux, a
//! GTK drawing area under it (`linux.rs`).
//!
//! Threads:
//! - main: owns the native view (AppKit and GTK are main-thread-only).
//! - player: demux, decode, playback clock. Sends frames to the renderer.
//! - audio: decodes the audio track and owns the output device stream; its
//!   playback position is the clock video follows.
//! - render: owns the wgpu device; draws the latest frame.

pub mod audio;
mod backdrop;
pub mod cards;
pub mod cutout;
pub mod scenes;
pub mod decode;
pub mod frames;
mod cursor;
mod ground;
pub mod timeline_audio;
pub mod timeline_video;
pub mod lut;
mod player;
pub mod renderer;
mod stretch;
pub mod titles;

#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "macos")]
mod macos;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use tauri::{AppHandle, Emitter, Manager, State};

use audio::Volume;
use player::PlayerCmd;

use crate::project::{ClipId, Color, Cursor, Grade, Mount, Placement, Zoom, zoom};

pub struct Plane {
    pub data: Vec<u8>,
    pub stride: u32,
    pub width: u32,
    pub height: u32,
}

/// A planar YUV frame: 4:2:0 when decoded, and 4:4:4 for a title or a card.
pub struct VideoFrame {
    pub planes: [Plane; 3],
    /// Presentation time in seconds.
    pub pts: f64,
    /// Width / height as displayed (sample aspect ratio applied).
    pub display_aspect: f64,
    /// 0 = BT.709, 1 = BT.601.
    pub matrix: u32,
    pub full_range: bool,
    /// How solid each pixel is, for a picture with see-through parts: the
    /// same size as the first plane, 255 solid.
    pub alpha: Option<Plane>,
}

impl VideoFrame {
    /// A small black frame, to be scaled to wherever it is shown.
    pub fn black(display_aspect: f64) -> VideoFrame {
        let plane = |value: u8, size: u32| Plane { data: vec![value; (size * size) as usize], stride: size, width: size, height: size };
        VideoFrame { planes: [plane(16, 16), plane(128, 8), plane(128, 8)], pts: 0.0, display_aspect, matrix: 0, full_range: false, alpha: None }
    }
}

/// One clip's frame, and how it is placed.
#[derive(Clone)]
pub struct Layer {
    pub frame: Arc<VideoFrame>,
    pub placement: Placement,
    /// How big it is at a scale of 1, as parts of the timeline's frame, for
    /// a title or a card. Footage is fitted in the frame instead.
    pub own_size: Option<(f64, f64)>,
    pub look: Look,
    pub effect: Effect,
    /// How its edge is drawn, for one that isn't just a rectangle.
    pub edge: Option<Edge>,
}

/// The edge of a layer. Lengths are parts of the layer's own height, before
/// it is cropped.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Edge {
    /// How round its corners are.
    pub corner: f64,
    /// How far in from its sides it takes to be solid, for a shadow; 0 for a
    /// sharp edge.
    pub blur: f64,
    /// What isn't drawn of it, so it can't be seen through what goes there.
    pub hole: Option<Hole>,
}

/// A rectangle with round corners somewhere in a layer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hole {
    /// Its middle, from the layer's.
    pub at: (f64, f64),
    /// Degrees clockwise, on top of the layer's own.
    pub rotation: f64,
    pub size: (f64, f64),
    pub corner: f64,
}

/// How a layer's colours are changed.
#[derive(Clone, Debug, Default)]
pub struct Look {
    pub grade: Grade,
    /// The grade's LUT, unless it has none or it couldn't be read.
    pub lut: Option<Arc<lut::Cube>>,
}

impl Look {
    /// How much of the LUT there is.
    pub fn lut_amount(&self) -> f64 {
        self.lut.as_ref().and(self.grade.lut.as_ref()).map_or(0.0, |l| l.amount)
    }

    /// Whether it leaves the picture as it was.
    pub fn is_plain(&self) -> bool {
        !self.grade.adjusts() && self.lut_amount() == 0.0
    }
}

/// Something tried on a clip, before it becomes an edit.
#[derive(Clone, Debug, PartialEq)]
pub enum Trying {
    Placement(Placement),
    Grade(Grade),
    Zooms(Vec<Zoom>),
    Mount(Mount),
    Cursor(Cursor),
}

/// What a transition does to a layer, besides moving or fading it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Effect {
    /// A colour it is mixed with, and how much of it, from 0 to 1.
    pub tint: Option<(Color, f64)>,
    /// The only part of the timeline's frame it is drawn in: left, top,
    /// right and bottom, from 0 to 1.
    pub window: Option<[f64; 4]>,
}

/// What a frame of the timeline shows: the layers that can be seen, bottom
/// to top, over black.
pub struct Picture {
    pub layers: Vec<Layer>,
    /// The frame's width over its height.
    pub aspect: f64,
}

impl Picture {
    /// The topmost layer's frame, or `None` where it is all black.
    pub fn top(&self) -> Option<&Arc<VideoFrame>> {
        self.layers.last().map(|l| &l.frame)
    }

    /// The only frame there is to draw, when it is just fitted in the frame
    /// with nothing to blend: then it needs no compositing.
    pub fn plain(&self) -> Option<&Arc<VideoFrame>> {
        match &self.layers[..] {
            [only] if only.placement == Placement::default() && only.own_size.is_none() && only.edge.is_none() && only.effect == Effect::default() && only.look.is_plain() && only.frame.alpha.is_none() => Some(&only.frame),
            _ => None,
        }
    }
}

pub enum RenderMsg {
    Resize { width: u32, height: u32 },
    View(renderer::View),
    /// A new frame is waiting in the [`FrameSlot`].
    FrameReady,
}

/// Latest-picture mailbox between the player and the renderer. A new frame
/// replaces one the renderer hasn't picked up yet, so a stalled renderer holds
/// at most one frame instead of a growing queue.
#[derive(Default)]
pub struct FrameSlot(Mutex<Option<Arc<Picture>>>);

impl FrameSlot {
    pub fn put(&self, picture: Arc<Picture>) {
        *self.0.lock().unwrap() = Some(picture);
    }

    pub fn take(&self) -> Option<Arc<Picture>> {
        self.0.lock().unwrap().take()
    }
}

/// A moment while the timeline last played at normal speed, and the timeline
/// second heard then.
#[derive(Default)]
pub struct Heard(Mutex<Option<(Instant, f64)>>);

impl Heard {
    fn set(&self, at: Instant, time: f64) {
        *self.0.lock().unwrap() = Some((at, time));
    }
}

pub struct Preview {
    player: Mutex<Sender<PlayerCmd>>,
    render: Mutex<Sender<RenderMsg>>,
    /// Bumped on every player command so an in-flight seek can give way.
    generation: Arc<AtomicU64>,
    /// Read by the audio callback directly, so changing it never interrupts
    /// the player (or cancels a seek).
    volume: Arc<Volume>,
    heard: Arc<Heard>,
    /// The window the picture is in: `main`, or [`PREVIEW_WINDOW`] when it
    /// has been detached.
    host: Mutex<String>,
}

/// The label of the preview's own window.
pub const PREVIEW_WINDOW: &str = "preview";

impl Preview {
    /// Plays this version of the project from now on, from timeline time
    /// `at`, or from where the playhead is.
    pub fn set_project(&self, project: Arc<crate::project::Project>, at: Option<f64>) -> Result<(), String> {
        self.player(PlayerCmd::SetProject { project, at })
    }

    /// Decodes the files `paths` picks, such as proxies, instead of the
    /// media files; `None` goes back to the media files.
    pub fn set_media_paths(&self, paths: Option<timeline_video::MediaPaths>) -> Result<(), String> {
        self.send(PlayerCmd::SetMediaPaths(paths))
    }

    /// Plays from timeline time `at`.
    pub fn play_from(&self, at: f64) -> Result<(), String> {
        self.player(PlayerCmd::Seek(at))?;
        self.player(PlayerCmd::Play)
    }

    pub fn pause(&self) -> Result<(), String> {
        self.player(PlayerCmd::Pause)
    }

    /// A moment while it last played at normal speed, and the timeline second
    /// heard then.
    pub fn heard(&self) -> Option<(Instant, f64)> {
        *self.heard.0.lock().unwrap()
    }

    /// Sends a command that supersedes any seek underway.
    fn player(&self, cmd: PlayerCmd) -> Result<(), String> {
        self.generation.fetch_add(1, Ordering::AcqRel);
        self.send(cmd)
    }

    /// Sends a command that leaves a seek underway to finish.
    fn send(&self, cmd: PlayerCmd) -> Result<(), String> {
        self.player.lock().unwrap().send(cmd).map_err(|_| "player thread stopped".to_string())
    }
}

/// Creates the native preview view under the main webview and starts the
/// player and render threads.
pub fn setup(app: &AppHandle) -> Result<(), String> {
    let (render_tx, render_rx) = mpsc::channel();
    let (player_tx, player_rx) = mpsc::channel();

    let slot = Arc::new(FrameSlot::default());
    let generation = Arc::new(AtomicU64::new(0));
    let volume = Arc::new(Volume::default());
    let heard = Arc::new(Heard::default());

    let player_app = app.clone();
    let player_render = render_tx.clone();
    let player_slot = slot.clone();
    let player_generation = generation.clone();
    let player_volume = volume.clone();
    let player_heard = heard.clone();
    std::thread::Builder::new()
        .name("preview-player".into())
        .spawn(move || player::run(player_rx, player_render, player_slot, player_generation, player_volume, player_heard, player_app))
        .map_err(|e| e.to_string())?;

    app.manage(Preview {
        player: Mutex::new(player_tx),
        render: Mutex::new(render_tx),
        generation,
        volume,
        heard,
        host: Mutex::new("main".into()),
    });

    #[cfg(target_os = "macos")]
    {
        use raw_window_handle::{AppKitDisplayHandle, AppKitWindowHandle, RawDisplayHandle, RawWindowHandle};

        let window = app.get_webview_window("main").ok_or("no main window")?;
        let render_app = app.clone();
        window
            .with_webview(move |webview| {
                let mtm = objc2::MainThreadMarker::new().expect("with_webview runs on the main thread");
                let native = match unsafe { macos::NativeView::insert_below(webview.inner(), mtm) } {
                    Ok(v) => v,
                    Err(e) => return eprintln!("[preview] native view: {e}"),
                };
                let instance = renderer::instance();
                let target = wgpu::SurfaceTargetUnsafe::RawHandle {
                    raw_display_handle: Some(RawDisplayHandle::AppKit(AppKitDisplayHandle::new())),
                    raw_window_handle: RawWindowHandle::AppKit(AppKitWindowHandle::new(native.ns_view_ptr())),
                };
                // SAFETY: the view outlives the surface; it is kept for the
                // lifetime of the app in a main-thread thread-local.
                let output = renderer::Output::Surface(match unsafe { instance.create_surface_unsafe(target) } {
                    Ok(s) => s,
                    Err(e) => return eprintln!("[preview] surface: {e}"),
                });
                native.install();
                std::thread::Builder::new()
                    .name("preview-render".into())
                    .spawn(move || renderer::run(instance, output, render_rx, slot, render_app))
                    .expect("spawn render thread");
            })
            .map_err(|e| e.to_string())?;
    }
    #[cfg(target_os = "linux")]
    {
        use gtk::prelude::Cast;

        let window = app.get_webview_window("main").ok_or("no main window")?;
        window
            .with_webview(|webview| {
                if let Err(e) = linux::install(webview.inner().upcast(), "main") {
                    eprintln!("[preview] drawing area: {e}");
                }
            })
            .map_err(|e| e.to_string())?;
        let instance = renderer::instance();
        let output = renderer::Output::Offscreen(Box::new(linux::show));
        let render_app = app.clone();
        std::thread::Builder::new()
            .name("preview-render".into())
            .spawn(move || renderer::run(instance, output, render_rx, slot, render_app))
            .map_err(|e| e.to_string())?;
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (render_rx, slot);
        eprintln!("[preview] the preview only supports macOS and Linux");
    }
    Ok(())
}

/// Moves the picture into window `label`, which then places it with
/// [`preview_set_rect`]. Windows hear `preview://host` with the label.
pub fn host_in(app: &AppHandle, label: &str) -> Result<(), String> {
    let label = label.to_string();
    let announce = {
        let app = app.clone();
        move |label: String| {
            *app.state::<Preview>().host.lock().unwrap() = label.clone();
            let _ = app.emit("preview://host", label);
        }
    };
    #[cfg(target_os = "macos")]
    {
        let window = app.get_webview_window(&label).ok_or_else(|| format!("no window {label}"))?;
        window
            .with_webview(move |webview| {
                let inner = webview.inner();
                // SAFETY: on the main thread, with the window's own webview.
                match macos::NativeView::with_mut(|v| unsafe { v.move_below(inner) }) {
                    Some(Ok(())) => announce(label),
                    Some(Err(e)) => eprintln!("[preview] couldn't move the picture: {e}"),
                    None => eprintln!("[preview] no picture to move"),
                }
            })
            .map_err(|e| e.to_string())?;
    }
    #[cfg(target_os = "linux")]
    {
        use gtk::prelude::Cast;

        let window = app.get_webview_window(&label).ok_or_else(|| format!("no window {label}"))?;
        window
            .with_webview(move |webview| match linux::install(webview.inner().upcast(), &label) {
                Ok(()) => {
                    linux::host(&label);
                    announce(label);
                }
                Err(e) => eprintln!("[preview] couldn't move the picture: {e}"),
            })
            .map_err(|e| e.to_string())?;
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    announce(label);
    Ok(())
}

/// Opens the preview's own window (or brings it forward). Its page asks for
/// the picture with [`preview_host_here`] once it is ready.
#[tauri::command]
pub fn preview_detach(app: AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window(PREVIEW_WINDOW) {
        return window.set_focus().map_err(|e| e.to_string());
    }
    tauri::WebviewWindowBuilder::new(&app, PREVIEW_WINDOW, tauri::WebviewUrl::default())
        .title("Montague Preview")
        .inner_size(960.0, 540.0)
        .min_inner_size(320.0, 180.0)
        .transparent(true)
        .build()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Puts the picture in the calling window.
#[tauri::command]
pub fn preview_host_here(app: AppHandle, window: tauri::WebviewWindow) -> Result<(), String> {
    host_in(&app, window.label())
}

/// Which window the picture is in.
#[tauri::command]
pub fn preview_host(preview: State<'_, Preview>) -> String {
    preview.host.lock().unwrap().clone()
}

/// Closes the preview's window; the picture goes back to the main window.
#[tauri::command]
pub fn preview_attach(app: AppHandle) -> Result<(), String> {
    match app.get_webview_window(PREVIEW_WINDOW) {
        Some(window) => window.close().map_err(|e| e.to_string()),
        None => host_in(&app, "main"),
    }
}

#[derive(serde::Serialize)]
pub struct Display {
    name: String,
    width: u32,
    height: u32,
}

/// The displays, for showing the preview full screen on one of them.
#[tauri::command]
pub fn preview_displays(app: AppHandle) -> Result<Vec<Display>, String> {
    let monitors = app.available_monitors().map_err(|e| e.to_string())?;
    Ok(monitors
        .iter()
        .enumerate()
        .map(|(i, m)| Display {
            name: m.name().cloned().unwrap_or_else(|| format!("Display {}", i + 1)),
            width: m.size().width,
            height: m.size().height,
        })
        .collect())
}

/// Shows the preview's window full screen on display `display` (an index
/// into [`preview_displays`]), or back in a window when `None`.
#[tauri::command]
pub fn preview_fullscreen(app: AppHandle, display: Option<usize>) -> Result<(), String> {
    let window = app.get_webview_window(PREVIEW_WINDOW).ok_or("the preview isn't in its own window")?;
    let Some(i) = display else { return window.set_fullscreen(false).map_err(|e| e.to_string()) };
    let monitors = app.available_monitors().map_err(|e| e.to_string())?;
    let monitor = monitors.get(i).ok_or("that display isn't connected")?;
    fullscreen_on(&window, monitor)
}

/// Shows `window` full screen on `monitor`.
pub(crate) fn fullscreen_on(window: &tauri::WebviewWindow, monitor: &tauri::Monitor) -> Result<(), String> {
    if window.is_fullscreen().unwrap_or(false) {
        window.set_fullscreen(false).map_err(|e| e.to_string())?;
    }
    // Into the display first: full screen fills the display the window is on.
    let at = monitor.position();
    window.set_position(tauri::PhysicalPosition::new(at.x + 40, at.y + 40)).map_err(|e| e.to_string())?;
    window.set_fullscreen(true).map_err(|e| e.to_string())
}

/// Places the preview over a rect of the calling window's webview, in CSS
/// pixels, with the height the page is laid out in. Ignored from a window
/// the picture isn't in.
#[tauri::command]
#[allow(clippy::too_many_arguments)] // A command's arguments are its fields.
pub fn preview_set_rect(
    window: tauri::WebviewWindow,
    preview: State<'_, Preview>,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    scale: f64,
    page_height: Option<f64>,
) -> Result<(), String> {
    if *preview.host.lock().unwrap() != window.label() {
        return Ok(());
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        let (app, label) = (window.app_handle().clone(), window.label().to_string());
        window
            .run_on_main_thread(move || {
                // Checked again here, where moves happen: a rect sent just
                // before the picture moved belongs to the old window.
                if *app.state::<Preview>().host.lock().unwrap() == label {
                    #[cfg(target_os = "macos")]
                    macos::NativeView::with(|v| v.set_rect(x, y, width, height, page_height));
                    #[cfg(target_os = "linux")]
                    linux::set_rect(x, y, width, height);
                }
            })
            .map_err(|e| e.to_string())?;
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let _ = (x, y, page_height);
    #[cfg(target_os = "linux")]
    let _ = page_height;

    let msg = RenderMsg::Resize {
        width: (width * scale).round() as u32,
        height: (height * scale).round() as u32,
    };
    preview.render.lock().unwrap().send(msg).map_err(|_| "render thread stopped".to_string())
}

#[tauri::command]
pub fn preview_play(preview: State<'_, Preview>) -> Result<(), String> {
    preview.player(PlayerCmd::Play)
}

/// How fast Play plays from now on: 1 normally, 1.5 or 2 for reviewing.
#[tauri::command]
pub fn preview_set_speed(preview: State<'_, Preview>, speed: f64) -> Result<(), String> {
    if !speed.is_finite() || speed <= 0.0 {
        return Err("the speed must be a number above 0".into());
    }
    preview.send(PlayerCmd::SetSpeed(speed))
}

/// Plays at `rate` times normal speed, negative backwards (J/K/L).
#[tauri::command]
pub fn preview_shuttle(preview: State<'_, Preview>, rate: f64) -> Result<(), String> {
    if !rate.is_finite() {
        return Err("the speed must be a number".into());
    }
    preview.player(PlayerCmd::Shuttle(rate))
}

#[tauri::command]
pub fn preview_pause(preview: State<'_, Preview>) -> Result<(), String> {
    preview.player(PlayerCmd::Pause)
}

/// Zooms the picture `zoom` times its fitted size and moves its centre by
/// `x` widths and `y` heights of the space it is in.
#[tauri::command]
pub fn preview_set_view(preview: State<'_, Preview>, zoom: f32, x: f32, y: f32) -> Result<(), String> {
    if !(zoom.is_finite() && zoom > 0.0 && x.is_finite() && y.is_finite()) {
        return Err("the view must be made of numbers".into());
    }
    let msg = RenderMsg::View(renderer::View { zoom, x, y });
    preview.render.lock().unwrap().send(msg).map_err(|_| "render thread stopped".to_string())
}

/// Output volume from 0.0 to 1.0. Mute is volume 0.
#[tauri::command]
pub fn preview_set_volume(preview: State<'_, Preview>, volume: f32) {
    preview.volume.set(volume);
}

#[tauri::command]
pub fn preview_seek(preview: State<'_, Preview>, time: f64) -> Result<(), String> {
    preview.player(PlayerCmd::Seek(time))
}

/// The font families titles can use.
#[tauri::command]
pub async fn title_fonts() -> Vec<String> {
    titles::families()
}

/// How big `title`'s box is in a frame of this size, as parts of its width
/// and height.
#[tauri::command]
pub async fn title_size(title: crate::project::Title, width: u32, height: u32) -> (f64, f64) {
    titles::inner_size(&title, (width.max(1), height.max(1)))
}

/// Where `card` is in a frame of this size, and how big, in a project whose
/// cards look like `look`.
#[tauri::command]
pub async fn card_place(card: crate::project::Card, look: crate::project::CardLook, width: u32, height: u32) -> cards::Place {
    cards::lay_out(&card.clamped(), &look.clamped(), (width.max(1), height.max(1))).place()
}

/// Draws `clip` as if it were placed like this, until the project next
/// changes, so the picture follows a drag before it becomes an edit; `None`
/// goes back to how it is.
#[tauri::command]
pub fn preview_try_placement(preview: State<'_, Preview>, clip: ClipId, placement: Option<Placement>) -> Result<(), String> {
    if placement.is_some_and(|p| !p.is_finite()) {
        return Err("a placement must be made of numbers".into());
    }
    // Left to finish what it's drawing, so the clips below don't come and go.
    preview.send(PlayerCmd::Try(placement.map(|p| (clip, Trying::Placement(p.clamped())))))
}

/// As [`preview_try_placement`], for a clip's colours.
#[tauri::command]
pub fn preview_try_grade(preview: State<'_, Preview>, clip: ClipId, grade: Option<Grade>) -> Result<(), String> {
    if grade.as_ref().is_some_and(|g| !g.is_finite()) {
        return Err("a change to colour must be made of numbers".into());
    }
    preview.send(PlayerCmd::Try(grade.map(|g| (clip, Trying::Grade(g.clamped())))))
}

/// As [`preview_try_placement`], for where a clip zooms in.
#[tauri::command]
pub fn preview_try_zooms(preview: State<'_, Preview>, clip: ClipId, zooms: Option<Vec<Zoom>>) -> Result<(), String> {
    if zooms.iter().flatten().any(|z| !z.is_finite()) {
        return Err("a zoom must be made of numbers".into());
    }
    preview.send(PlayerCmd::Try(zooms.map(|z| (clip, Trying::Zooms(zoom::settled(&z))))))
}

/// As [`preview_try_placement`], for how the pointer is drawn.
#[tauri::command]
pub fn preview_try_cursor(preview: State<'_, Preview>, clip: ClipId, cursor: Option<Cursor>) -> Result<(), String> {
    if cursor.is_some_and(|c| !c.is_finite()) {
        return Err("a cursor must be made of numbers".into());
    }
    preview.send(PlayerCmd::Try(cursor.map(|c| (clip, Trying::Cursor(c.clamped())))))
}

/// As [`preview_try_placement`], for the background a clip is set on.
#[tauri::command]
pub fn preview_try_mount(preview: State<'_, Preview>, clip: ClipId, mount: Option<Mount>) -> Result<(), String> {
    if mount.is_some_and(|m| !m.is_finite()) {
        return Err("a background must be made of numbers".into());
    }
    preview.send(PlayerCmd::Try(mount.map(|m| (clip, Trying::Mount(m.clamped())))))
}

/// Loops playback over `[start, end]` timeline seconds; `None` stops.
#[tauri::command]
pub fn preview_set_loop(preview: State<'_, Preview>, range: Option<(f64, f64)>) -> Result<(), String> {
    preview.send(PlayerCmd::SetLoop(range))
}
