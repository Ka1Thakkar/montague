//! The open project, as Tauri commands: the UI sends edits and file actions,
//! and after every change gets a `project://changed` snapshot while the
//! player gets the new project. Also the app menu, whose items go to the UI
//! as `menu` events so menu and keyboard take the same path.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tauri::menu::{Menu, MenuItemBuilder, SubmenuBuilder};
use tauri::{AppHandle, Emitter, Manager, Runtime, State};

use crate::export::{self, ExportError};
use crate::fonts::Fonts;
use crate::preview::{Preview, decode};
use crate::project::{MediaId, Project, ShortId};
use crate::project::session::{Edit, Probe, Session, Snapshot};
use crate::project::subtitles;
use crate::proxy::{self, Proxies};

#[derive(Default)]
pub struct Workspace(Mutex<Inner>);

#[derive(Default)]
pub(crate) struct Inner {
    pub(crate) session: Session,
    /// Counts snapshots sent, so the UI can tell a newer one from an older.
    seq: u64,
    /// The proposals playing instead of the project as it is, if any.
    showing: Option<Showing>,
    /// What the player has.
    playing: Option<Arc<Project>>,
}

/// Proposals to play before they're applied: a changeset, or one of its
/// proposals. Changeset ids are only unique within a session.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Showing {
    session: u64,
    changeset: u64,
    proposal: Option<u64>,
}

/// A snapshot as the UI receives it.
#[derive(Clone, serde::Serialize)]
struct Published<'a> {
    seq: u64,
    #[serde(flatten)]
    snapshot: Snapshot<'a>,
}

impl Workspace {
    pub(crate) fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        // A panic mid-edit can't leave the session half-changed (ops are all
        // or nothing), so carry on with it.
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Inner {
    /// What the player should have now, when it's not what it has: the
    /// proposals being shown, or the project once they're applied, rejected
    /// or no longer fit.
    fn next_to_play(&mut self) -> Option<Arc<Project>> {
        let shown = self
            .showing
            .filter(|s| s.session == self.session.id())
            .and_then(|s| self.session.preview(s.changeset, s.proposal).ok())
            .map(|p| p.project);
        if shown.is_none() {
            self.showing = None;
        }
        let project = shown.as_ref().unwrap_or(self.session.project());
        if self.playing.as_deref() == Some(project) {
            return None;
        }
        let project = Arc::new(project.clone());
        self.playing = Some(project.clone());
        Some(project)
    }

    /// Has what is on screen drawn again, as something outside the project
    /// that it is drawn with has changed.
    pub(crate) fn redraw(&mut self, app: &AppHandle) -> Result<(), String> {
        self.playing = None;
        self.publish(app, true)
    }

    /// Tells the UI (and, when the project changed, the player) about the
    /// session's current state. Called with the session locked, so they hear
    /// about changes in order.
    pub(crate) fn publish(&mut self, app: &AppHandle, project_changed: bool) -> Result<(), String> {
        self.seq += 1;
        let published = Published { seq: self.seq, snapshot: self.session.snapshot() };
        app.emit("project://changed", published).map_err(|e| e.to_string())?;
        if (project_changed || self.showing.is_some())
            && let Some(project) = self.next_to_play()
        {
            app.state::<Preview>().set_project(project, None)?;
        }
        if project_changed {
            self.prepare_files(app);
        }
        Ok(())
    }

    /// Has the project's files made ready in the background: proxies and
    /// transcripts, for those without.
    fn prepare_files(&self, app: &AppHandle) {
        let project = self.session.project();
        if let Some(proxies) = app.try_state::<ProxyState>() {
            for media in project.media.values().filter(|m| m.has_video && !m.still) {
                proxies.proxies.request(&media.path);
            }
        }
        if let Some(speech) = app.try_state::<crate::speech::Speech>() {
            speech.request_project(project);
        }
    }
}

/// The export running in the background, if any: set its flag to cancel it.
#[derive(Default)]
pub struct Exports(Mutex<Option<Arc<AtomicBool>>>);

impl Exports {
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Arc<AtomicBool>>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Cancels the running export and waits a little for it to clear up its
    /// partial file; for quitting.
    pub fn stop(&self) {
        let Some(cancel) = self.lock().clone() else { return };
        cancel.store(true, Ordering::Relaxed);
        let deadline = Instant::now() + Duration::from_secs(3);
        while self.lock().is_some() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

#[derive(Clone, serde::Serialize)]
struct ExportProgress {
    fraction: f64,
}

/// Proxies for the preview, made in the background, and whether to use them.
pub struct ProxyState {
    proxies: Arc<Proxies>,
    enabled: AtomicBool,
}

impl ProxyState {
    /// `original`'s proxy, once it is ready.
    pub fn lookup(&self, original: &std::path::Path) -> Option<PathBuf> {
        self.proxies.lookup(original)
    }

    /// Tells the player which files to decode.
    fn apply(&self, app: &AppHandle) -> Result<(), String> {
        let paths = self.enabled.load(Ordering::Acquire).then(|| {
            let proxies = self.proxies.clone();
            Arc::new(move |original: &std::path::Path| proxies.lookup(original)) as crate::preview::timeline_video::MediaPaths
        });
        app.state::<Preview>().set_media_paths(paths)
    }
}

pub fn setup(app: &AppHandle) -> Result<(), String> {
    let cache = app.path().app_cache_dir().map_err(|e| e.to_string())?.join("proxies");
    let events = app.clone();
    let proxies = Proxies::start(cache, move |event| {
        let ready = event.status == proxy::Status::Ready;
        let _ = events.emit("proxy://status", event);
        if ready && let Some(state) = events.try_state::<ProxyState>() {
            let _ = state.apply(&events);
        }
    });
    app.manage(ProxyState { proxies, enabled: AtomicBool::new(true) });
    app.state::<ProxyState>().apply(app)?;
    app.manage(Workspace::default());
    app.manage(Exports::default());
    app.state::<Workspace>().lock().publish(app, true)?;

    // Dev hook: import a file at startup.
    if let Ok(path) = std::env::var("MONTAGUE_PREVIEW_OPEN") {
        let app = app.clone();
        std::thread::spawn(move || {
            // Give the render thread a moment to come up and size the surface.
            std::thread::sleep(std::time::Duration::from_millis(1500));
            if let Err(e) = import(&app, vec![path.into()], None, false) {
                eprintln!("[workspace] {e}");
            }
        });
    }
    Ok(())
}

/// Imports files to the end of the timeline, or with `over`, on top of what
/// is there at that time, or `unplaced`, only into the project.
fn import(app: &AppHandle, paths: Vec<PathBuf>, over: Option<f64>, unplaced: bool) -> Result<(), String> {
    let workspace = app.state::<Workspace>();
    // Probing can be slow, so it runs unlocked; the files go into the
    // project that asked for them or nowhere.
    let session = workspace.lock().session.id();
    let mut probes: Vec<Probe> = Vec::new();
    let mut failures = Vec::new();
    for path in paths {
        match decode::probe(&path) {
            Ok(p) => probes.push(p),
            Err(e) => failures.push(format!("{}: {e}", path.file_name().unwrap_or(path.as_os_str()).to_string_lossy())),
        }
    }
    let mut inner = workspace.lock();
    if inner.session.id() != session {
        return Err("another project was opened while importing, so nothing was imported".into());
    }
    if !probes.is_empty() {
        match over {
            Some(at) => inner.session.import_on_top(&probes, at),
            None if unplaced => inner.session.import_unplaced(&probes),
            None => inner.session.import(&probes),
        }
        .map_err(|e| e.to_string())?;
        inner.publish(app, true)?;
    }
    if failures.is_empty() { Ok(()) } else { Err(format!("could not import {}", failures.join("; "))) }
}

/// The project's files that aren't where they were.
#[tauri::command]
pub async fn media_missing(workspace: State<'_, Workspace>) -> Result<Vec<MediaId>, String> {
    let files: Vec<_> = workspace.lock().session.project().media.values().map(|m| (m.id, m.path.clone())).collect();
    Ok(files.into_iter().filter(|(_, path)| !path.exists()).map(|(id, _)| id).collect())
}

/// Missing files are back: gets them ready again.
#[tauri::command]
pub fn media_found(app: AppHandle, workspace: State<'_, Workspace>) {
    workspace.lock().prepare_files(&app);
}

/// Reads `media` from the file at `path` instead. Other missing files found
/// in the same folder are picked up too. Returns how many changed.
#[tauri::command]
pub async fn media_relink(app: AppHandle, workspace: State<'_, Workspace>, media: MediaId, path: PathBuf) -> Result<usize, String> {
    let (session, others) = {
        let inner = workspace.lock();
        let others: Vec<_> = inner.session.project().media.values().filter(|m| m.id != media).map(|m| (m.id, m.path.clone())).collect();
        (inner.session.id(), others)
    };
    let probe = decode::probe(&path).map_err(|e| format!("could not read {}: {e}", path.display()))?;
    let mut files = vec![(media, probe)];
    for (id, old) in others.into_iter().filter(|(_, old)| !old.exists()) {
        let Some(here) = old.file_name().map(|name| path.with_file_name(name)).filter(|p| p.exists()) else { continue };
        files.extend(decode::probe(&here).ok().map(|probe| (id, probe)));
    }
    let mut inner = workspace.lock();
    if inner.session.id() != session {
        return Err("another project was opened meanwhile, so nothing changed".into());
    }
    let changed = inner.session.relink(&files).map_err(|e| e.to_string())?;
    inner.publish(&app, true)?;
    Ok(changed)
}

/// Every media file's proxy status, for the UI when it starts.
#[tauri::command]
pub fn proxy_statuses(proxies: State<'_, ProxyState>) -> Vec<proxy::Event> {
    proxies.proxies.statuses()
}

/// Previews from proxies where they are ready, or from the media files.
#[tauri::command]
pub fn proxy_set_enabled(app: AppHandle, proxies: State<'_, ProxyState>, enabled: bool) -> Result<(), String> {
    if proxies.enabled.swap(enabled, Ordering::AcqRel) != enabled {
        proxies.apply(&app)?;
    }
    Ok(())
}

/// Plays the project as changeset `changeset`, or one of its proposals,
/// would leave it; with none, plays the project as it is. From timeline time
/// `at`. Not async, so it stays in order with seeks.
#[tauri::command]
pub fn project_play(app: AppHandle, workspace: State<'_, Workspace>, changeset: Option<u64>, proposal: Option<u64>, at: f64) -> Result<(), String> {
    let mut inner = workspace.lock();
    inner.showing = changeset.map(|changeset| Showing { session: inner.session.id(), changeset, proposal });
    // The player may have it already (`publish` sends the project as soon as
    // proposals are rejected), but not from `at`.
    match inner.next_to_play().or_else(|| inner.playing.clone()) {
        Some(project) => app.state::<Preview>().set_project(project, Some(at)),
        None => Ok(()),
    }
}

/// Opens a short's timeline, or with none the full video's, at `at` seconds.
/// Not async, so it stays in order with seeks.
#[tauri::command]
pub fn timeline_open(app: AppHandle, workspace: State<'_, Workspace>, short: Option<ShortId>, at: f64) -> Result<(), String> {
    let mut inner = workspace.lock();
    inner.session.open_timeline(short).map_err(|e| e.to_string())?;
    // Proposals playing are for the timeline that was open.
    inner.showing = None;
    if let Some(project) = inner.next_to_play() {
        app.state::<Preview>().set_project(project, Some(at))?;
    }
    inner.publish(&app, true)
}

/// What became of a part of the full video made into a short.
#[derive(serde::Serialize)]
pub struct Made {
    /// How long the short is, seconds.
    length: f64,
    /// The scenes there, which aren't in it: they are drawn for a wide frame.
    scenes: Vec<String>,
}

/// Makes a short from `ranges` of the full video, seconds, and opens it. When
/// the full video has subtitles so does the short, in its own style.
#[tauri::command]
pub fn short_make(app: AppHandle, workspace: State<'_, Workspace>, speech: State<'_, crate::speech::Speech>, ranges: Vec<(f64, f64)>) -> Result<Made, String> {
    let mut inner = workspace.lock();
    let full = inner.session.project();
    let subtitled = full.subtitles().is_some_and(|(t, _)| !t.hidden && !t.clips.is_empty());
    let inside = |c: &crate::project::Clip| ranges.iter().any(|&(from, to)| c.start.as_secs_f64() < to && c.end().as_secs_f64() > from);
    let scenes = full.tracks.iter().flat_map(|t| &t.clips).filter(|c| inside(c)).filter_map(|c| c.scene.as_ref()).map(|s| s.name.clone()).collect();
    let made = inner.session.edit_then(&Edit::MakeShort { ranges: ranges.clone(), name: None }, |project| {
        let (transcripts, _) = crate::subtitles::gather(project, &speech.transcripts);
        let update = subtitles::update(project, &transcripts, false);
        (subtitled && !update.is_empty()).then(|| update.edit(false))
    });
    made.map_err(|e| e.to_string())?;
    let length = inner.session.project().duration().as_secs_f64();
    inner.publish(&app, true)?;
    Ok(Made { length, scenes })
}

/// The current snapshot, for the UI when it starts.
#[tauri::command]
pub fn project_snapshot(workspace: State<'_, Workspace>) -> Result<serde_json::Value, String> {
    let inner = workspace.lock();
    serde_json::to_value(Published { seq: inner.seq, snapshot: inner.session.snapshot() }).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn project_new(app: AppHandle, workspace: State<'_, Workspace>) -> Result<(), String> {
    let mut inner = workspace.lock();
    inner.session = Session::default();
    Fonts::open(&app, None);
    inner.publish(&app, true)
}

// File and decoder work runs off the main thread (async commands do), and
// without the workspace locked, so edits (which run on the main thread)
// never wait for the disk.

#[tauri::command]
pub async fn project_open(app: AppHandle, workspace: State<'_, Workspace>, path: PathBuf) -> Result<(), String> {
    // The page asked about unsaved changes just before this; anything
    // changed while loading wasn't covered by that answer.
    let asked = workspace.lock().session.version();
    let mut opened = Session::open(&path).map_err(|e| format!("could not open {}: {e}", path.display()))?;
    opened.fill_shapes(|path| decode::probe(path).ok().map(|p| p.aspect).filter(|a| *a > 0.0));
    let mut inner = workspace.lock();
    if inner.session.version() != asked {
        return Err("the project changed while opening another; open it again to replace it".into());
    }
    // Before it is drawn.
    Fonts::open(&app, opened.path());
    inner.session = opened;
    inner.publish(&app, true)
}

/// Saves to `path` (Save As) or where it was last saved; returns where.
#[tauri::command]
pub async fn project_save(
    app: AppHandle,
    workspace: State<'_, Workspace>,
    path: Option<PathBuf>,
) -> Result<PathBuf, String> {
    let save = workspace.lock().session.prepare_save(path.as_deref()).map_err(|e| format!("could not save: {e}"))?;
    save.write().map_err(|e| format!("could not save: {e}"))?;
    let mut inner = workspace.lock();
    inner.session.finish_save(&save);
    inner.publish(&app, false)?;
    drop(inner);
    save.write_fonts(&app.state::<Fonts>())?;
    Ok(save.dir)
}

/// The kinds of file that can be exported here.
#[tauri::command]
pub fn export_formats() -> Vec<export::Format> {
    export::Format::available()
}

/// Renders the project as it is now to `path`, in the background. Without
/// `replace`, a file already there is left alone.
/// Progress arrives as `export://progress`, then one of `export://done`,
/// `export://cancelled` or `export://failed`. Editing carries on meanwhile;
/// the export keeps the state it started from.
#[tauri::command]
pub fn project_export(
    app: AppHandle,
    workspace: State<'_, Workspace>,
    exports: State<'_, Exports>,
    path: PathBuf,
    options: export::Options,
    replace: bool,
) -> Result<(), String> {
    if !replace && path.exists() {
        return Err(format!("{} already exists; pick another name", path.display()));
    }
    let subtitles = export::subtitles_path(&path);
    // Agreeing to replace the video is agreeing to replace what goes with it;
    // for a new one, nobody was asked about the file.
    if !(replace && path.exists()) && options.subtitles == export::SubtitlesOut::File && subtitles.exists() {
        return Err(format!("{} already exists; pick another name", subtitles.display()));
    }
    let project = workspace.lock().session.project().clone();
    start_export(app, &exports, vec![(project, path)], options)
}

/// Renders every short that has something on it into the folder `dir`, each
/// named after itself, one after another. As [`project_export`] otherwise.
/// Without `replace`, when files by those names are there it only says which.
#[tauri::command]
pub fn shorts_export(
    app: AppHandle,
    workspace: State<'_, Workspace>,
    exports: State<'_, Exports>,
    dir: PathBuf,
    options: export::Options,
    replace: bool,
) -> Result<Vec<String>, String> {
    // A range is of one timeline.
    let options = export::Options { from: None, to: None, ..options };
    let jobs = export::shorts(workspace.lock().session.project(), &dir, options.format);
    if jobs.is_empty() {
        return Err("there is nothing on any of the shorts".into());
    }
    let written = |path: &PathBuf| std::iter::once(path.clone()).chain((options.subtitles == export::SubtitlesOut::File).then(|| export::subtitles_path(path)));
    let there: Vec<String> = jobs.iter().flat_map(|(_, path)| written(path)).filter(|p| p.exists()).filter_map(|p| Some(p.file_name()?.to_string_lossy().into_owned())).collect();
    if !replace && !there.is_empty() {
        return Ok(there);
    }
    start_export(app, &exports, jobs, options)?;
    Ok(Vec::new())
}

/// What was written, for the UI: the last file, and how many there are.
#[derive(Clone, serde::Serialize)]
struct Finished {
    #[serde(flatten)]
    last: export::Exported,
    count: usize,
}

/// Renders `jobs` in the background, one after another.
fn start_export(app: AppHandle, exports: &Exports, jobs: Vec<(Project, PathBuf)>, options: export::Options) -> Result<(), String> {
    let mut running = exports.lock();
    if running.is_some() {
        return Err("an export is already running".into());
    }
    let cancel = Arc::new(AtomicBool::new(false));
    *running = Some(cancel.clone());
    let thread_app = app.clone();
    let spawned = std::thread::Builder::new().name("montague-export".into()).spawn(move || {
        let app = thread_app;
        let mut reported = Instant::now() - Duration::from_secs(1);
        let count = jobs.len();
        // Longer ones are more of the work.
        let total: f64 = jobs.iter().map(|(p, _)| p.duration().as_secs_f64()).sum();
        let mut before = 0.0;
        let mut result = Err((ExportError::Empty, String::new()));
        for (project, path) in jobs {
            let length = project.duration().as_secs_f64();
            let one = export::export(Arc::new(project), &path, &options, &mut |fraction| {
                if reported.elapsed() >= Duration::from_millis(100) {
                    reported = Instant::now();
                    let _ = app.emit("export://progress", ExportProgress { fraction: (before + fraction * length) / total.max(f64::EPSILON) });
                }
                !cancel.load(Ordering::Relaxed)
            });
            before += length;
            let name = if count > 1 { format!(" {}", path.file_name().unwrap_or_default().to_string_lossy()) } else { String::new() };
            result = one.map_err(|e| (e, name));
            // Those before it are finished files, and stay.
            if result.is_err() {
                break;
            }
        }
        app.state::<Exports>().lock().take();
        let _ = match result {
            Ok(last) => app.emit("export://done", Finished { last, count }),
            Err((ExportError::Cancelled, _)) => app.emit("export://cancelled", ()),
            Err((e, name)) => app.emit("export://failed", format!("could not export{name}: {e}")),
        };
    });
    if let Err(e) = spawned {
        running.take();
        return Err(format!("could not start the export: {e}"));
    }
    Ok(())
}

#[tauri::command]
pub fn export_cancel(exports: State<'_, Exports>) {
    if let Some(cancel) = exports.lock().as_ref() {
        cancel.store(true, Ordering::Relaxed);
    }
}

#[tauri::command]
pub async fn project_import(app: AppHandle, paths: Vec<PathBuf>, over: Option<f64>, unplaced: Option<bool>) -> Result<(), String> {
    if over.is_some_and(|t| !t.is_finite()) {
        return Err("the time must be a number".into());
    }
    import(&app, paths, over, unplaced.unwrap_or(false))
}

#[tauri::command]
pub fn project_edit(app: AppHandle, workspace: State<'_, Workspace>, edit: Edit) -> Result<(), String> {
    let mut inner = workspace.lock();
    inner.session.edit(&edit).map_err(|e| e.to_string())?;
    inner.publish(&app, true)
}

#[tauri::command]
pub fn project_undo(app: AppHandle, workspace: State<'_, Workspace>) -> Result<Option<String>, String> {
    let mut inner = workspace.lock();
    let undone = inner.session.undo();
    if undone.is_some() {
        inner.publish(&app, true)?;
    }
    Ok(undone)
}

#[tauri::command]
pub fn project_redo(app: AppHandle, workspace: State<'_, Workspace>) -> Result<Option<String>, String> {
    let mut inner = workspace.lock();
    let redone = inner.session.redo();
    if redone.is_some() {
        inner.publish(&app, true)?;
    }
    Ok(redone)
}

/// The app menu. Keys without a modifier (Space, S, Delete) stay with the
/// page so they never fire while typing in a text field.
pub fn menu<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<Menu<R>> {
    let item = |id: &str, text: &str, accelerator: Option<&str>| {
        let mut b = MenuItemBuilder::with_id(id, text);
        if let Some(a) = accelerator {
            b = b.accelerator(a);
        }
        b.build(app)
    };
    let quit = item("quit", "Quit Montague", Some("CmdOrCtrl+Q"))?;
    let settings = item("settings", "Settings…", Some("CmdOrCtrl+Comma"))?;

    let menu = Menu::new(app)?;
    #[cfg(target_os = "macos")]
    {
        let app_menu = SubmenuBuilder::new(app, "Montague")
            .about(None)
            .separator()
            .item(&settings)
            .separator()
            .services()
            .separator()
            .hide()
            .hide_others()
            .show_all()
            .separator()
            .item(&quit)
            .build()?;
        menu.append(&app_menu)?;
    }
    let file = SubmenuBuilder::new(app, "File")
        .item(&item("new", "New Project", Some("CmdOrCtrl+N"))?)
        .item(&item("open", "Open Project…", Some("CmdOrCtrl+O"))?)
        .separator()
        .item(&item("save", "Save", Some("CmdOrCtrl+S"))?)
        .item(&item("save_as", "Save As…", Some("CmdOrCtrl+Shift+S"))?)
        .separator()
        .item(&item("import", "Import Media…", Some("CmdOrCtrl+I"))?)
        .item(&item("import_on_top", "Add on Top at Playhead…", Some("CmdOrCtrl+Shift+I"))?)
        .item(&item("add_title", "Add Title at Playhead", Some("CmdOrCtrl+T"))?)
        .item(&item("voice_over", "Record Voice-over…", Some("CmdOrCtrl+Shift+R"))?);
    #[cfg(target_os = "macos")]
    let file = file.item(&item("record_screen", "Record Screen…", None)?);
    let file = file
        .item(&item("new_thumbnail", "New Thumbnail from This Frame", None)?)
        .item(&item("export", "Export…", Some("CmdOrCtrl+E"))?)
        .separator()
        .item(&item("project_settings", "Project Settings…", None)?)
        .separator()
        .close_window();
    #[cfg(not(target_os = "macos"))]
    let file = file.separator().item(&quit);
    menu.append(&file.build()?)?;

    let edit = SubmenuBuilder::new(app, "Edit")
        .item(&item("undo", "Undo", Some("CmdOrCtrl+Z"))?)
        .item(&item("redo", "Redo", Some("CmdOrCtrl+Shift+Z"))?)
        .separator()
        .cut()
        .copy()
        .paste()
        .item(&item("paste_insert", "Paste and Make Room", Some("CmdOrCtrl+Shift+V"))?)
        .item(&item("duplicate", "Duplicate", Some("CmdOrCtrl+D"))?)
        .select_all()
        .separator()
        .item(&item("split", "Split at Playhead (S)", None)?)
        .item(&item("delete", "Delete (⌫)", None)?)
        .item(&item("ripple_delete", "Ripple Delete (⇧⌫)", None)?)
        .item(&item("detach_sound", "Detach Sound", None)?)
        .item(&item("freeze", "Freeze Frame at Playhead", None)?)
        .item(&item("keyframe", "Add or Remove Keyframe (⌥K)", None)?)
        .separator()
        .item(&item("nudge_left", "Nudge Earlier (,)", None)?)
        .item(&item("nudge_right", "Nudge Later (.)", None)?)
        .item(&item("slip_left", "Slip to an Earlier Part (⌥,)", None)?)
        .item(&item("slip_right", "Slip to a Later Part (⌥.)", None)?);
    // Elsewhere settings live at the foot of the Edit menu.
    #[cfg(not(target_os = "macos"))]
    let edit = edit.separator().item(&settings);
    menu.append(&edit.build()?)?;

    let mark = SubmenuBuilder::new(app, "Mark")
        .item(&item("add_marker", "Add or Rename Marker (⇧M)", None)?)
        .item(&item("next_marker", "Next Marker (⇧↓)", None)?)
        .item(&item("previous_marker", "Previous Marker (⇧↑)", None)?)
        .separator()
        .item(&item("mark_in", "Set Range Start (I)", None)?)
        .item(&item("mark_out", "Set Range End (O)", None)?)
        .item(&item("clear_marks", "Clear Range", Some("Alt+X"))?)
        .separator()
        .item(&item("go_in", "Go to Range Start (⇧I)", None)?)
        .item(&item("go_out", "Go to Range End (⇧O)", None)?)
        .separator()
        .item(&item("toggle_loop", "Loop Playback", Some("CmdOrCtrl+L"))?)
        .build()?;
    menu.append(&mark)?;

    let view = SubmenuBuilder::new(app, "View")
        .item(&item("palette", "Ask or Find…", Some("CmdOrCtrl+K"))?)
        .separator()
        .item(&item("toggle_proxies", "Preview from Proxies", None)?)
        .item(&item("toggle_safe_areas", "Safe Areas", None)?)
        .build()?;
    menu.append(&view)?;

    // Shift with a panel's key puts it in a window of its own, or back.
    let pop_out = SubmenuBuilder::new(app, "Pop Out or Put Back")
        .item(&item("pop_media", "Media", Some("CmdOrCtrl+Alt+Shift+1"))?)
        .item(&item("pop_inspector", "Inspector", Some("CmdOrCtrl+Alt+Shift+2"))?)
        .item(&item("pop_agent", "Agent", Some("CmdOrCtrl+Alt+Shift+3"))?)
        .item(&item("pop_timeline", "Timeline", Some("CmdOrCtrl+Alt+Shift+4"))?)
        .item(&item("pop_preview", "Preview", Some("CmdOrCtrl+Alt+Shift+5"))?)
        .item(&item("pop_script", "Script", Some("CmdOrCtrl+Alt+Shift+6"))?)
        .build()?;
    let window = SubmenuBuilder::new(app, "Window")
        .minimize()
        .fullscreen()
        .separator()
        .item(&item("show_media", "Media", Some("CmdOrCtrl+Alt+1"))?)
        .item(&item("show_inspector", "Inspector", Some("CmdOrCtrl+Alt+2"))?)
        .item(&item("show_agent", "Agent", Some("CmdOrCtrl+Alt+3"))?)
        .item(&pop_out)
        .build()?;
    menu.append(&window)?;
    Ok(menu)
}

pub fn on_menu_event<R: Runtime>(app: &AppHandle<R>, id: &str) {
    if id == "quit" {
        // Closing the window lets the page ask about unsaved changes; the
        // app exits when its last window closes.
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.close();
        }
        return;
    }
    // To the window in front, when it has clips to edit. Where the panels go
    // is the main one's to say.
    let panels = id.starts_with("show_") || id.starts_with("pop_");
    let front = app.webview_windows().into_iter().find(|(label, w)| !panels && crate::panels::takes_edits(label) && w.is_focused().unwrap_or(false));
    let _ = app.emit_to(front.map_or("main".into(), |(label, _)| label), "menu", id);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proposals_play_until_they_are_settled() {
        use crate::project::Time;
        use crate::project::changeset::Intent;
        let mut inner = Inner::default();
        let probe = Probe {
            path: "/media/talk.mp4".into(),
            duration: Time::from_secs_f64(10.0),
            has_video: true,
            has_audio: true,
            width: 1280,
            height: 720,
            fps: 25.0,
            still: false,
            aspect: 16.0 / 9.0,
        };
        inner.session.import(&[probe]).unwrap();
        let media = *inner.session.project().media.keys().next().unwrap();
        let length = |p: Option<Arc<Project>>| p.map(|p| p.duration().as_secs_f64());
        assert_eq!(length(inner.next_to_play()), Some(10.0));
        assert_eq!(length(inner.next_to_play()), None, "the player has it already");

        let c = inner.session.open_changeset("Tidy", "agent");
        let first = inner.session.propose(c, "One", Intent::CutSource { media, ranges: vec![(2.0, 3.0)] }).unwrap();
        inner.showing = Some(Showing { session: inner.session.id(), changeset: c, proposal: None });
        assert_eq!(length(inner.next_to_play()), Some(9.0));
        // The agent adds to it while it plays.
        inner.session.propose(c, "Two", Intent::CutSource { media, ranges: vec![(6.0, 8.0)] }).unwrap();
        assert_eq!(length(inner.next_to_play()), Some(7.0));
        inner.showing = Some(Showing { session: inner.session.id(), changeset: c, proposal: Some(first) });
        assert_eq!(length(inner.next_to_play()), Some(9.0));

        // Rejected: back to the project, and it stays there.
        inner.session.reject_changeset(c).unwrap();
        assert_eq!(length(inner.next_to_play()), Some(10.0));
        assert_eq!(inner.showing, None);

        // Another project never shows the last one's.
        let c = inner.session.open_changeset("Tidy", "agent");
        inner.session.propose(c, "One", Intent::CutSource { media, ranges: vec![(2.0, 3.0)] }).unwrap();
        inner.showing = Some(Showing { session: inner.session.id(), changeset: c, proposal: None });
        inner.session = Session::default();
        assert_eq!(length(inner.next_to_play()), Some(0.0));
        assert_eq!(inner.showing, None);
    }
}
