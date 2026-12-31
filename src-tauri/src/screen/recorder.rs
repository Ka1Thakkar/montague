//! Runs a recording from the picker to the timeline.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tauri::image::Image;
use tauri::menu::MenuBuilder;
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State};

use super::Options;
use super::clicks;
use super::capture::{self, Awake, Capture, Event, Picked, Picker, Presses};
use super::movie::Movie;
use super::pointer::{self, Area, Log};
use crate::preview::{Preview, decode};
use crate::project::ShortId;
use crate::voice::Beside;
use crate::workspace::Workspace;

const COUNT: u32 = 3;
/// For Montague's windows to be gone from the picture.
const TO_HIDE: Duration = Duration::from_millis(500);
/// Pictures waiting to be encoded, 9 MB or so each. Past this new ones are
/// left out, and the one before them stays a little longer.
const MOST_WAITING: usize = 12;
/// How far the file is behind what is shown, so a picture on its way still
/// goes where it belongs.
const BEHIND: Duration = Duration::from_millis(400);
/// Between looks at the pointer.
const LOOK: Duration = Duration::from_millis(8);
/// How many of those go by between looks at its shape, which take longer.
const SHAPE_EVERY: u32 = 4;
const TRAY: &str = "recording";

/// The recording there is, if any.
#[derive(Default)]
pub struct Recorder(Mutex<Stage>);

#[derive(Default)]
enum Stage {
    #[default]
    None,
    /// Being chosen, or counted in to. Set the flag to give up.
    Starting(Arc<AtomicBool>),
    On(Box<Recording>),
    /// Being written out.
    Ending,
}

struct Recording {
    files: Files,
    zero: Instant,
    capture: Capture,
    writing: Writing,
    voice: Option<Beside>,
    pointer: Watching,
    /// Open until the end, as macOS shows what is recorded with it.
    picker: Option<Picker>,
    hidden: bool,
    /// The timeline it was started from.
    session: u64,
    on: Option<ShortId>,
    _awake: Awake,
}

/// Where its parts go.
#[derive(Clone)]
struct Files {
    screen: PathBuf,
    voice: PathBuf,
    /// The voice until it is finished.
    raw: PathBuf,
    pointer: PathBuf,
}

impl Files {
    /// The first "Screen 1" not taken in the folder `dir`.
    fn in_folder(dir: &Path) -> Files {
        let named = |n: u32| {
            let screen = dir.join(format!("Screen {n}.mp4"));
            Files { voice: dir.join(format!("Screen {n} voice.wav")), raw: dir.join(format!("Screen {n} voice (unfinished).wav")), pointer: pointer::beside(&screen), screen }
        };
        (1..).map(named).find(|f| !f.all().iter().any(|p| p.exists())).expect("some number is free")
    }

    fn all(&self) -> [&PathBuf; 4] {
        [&self.screen, &self.voice, &self.raw, &self.pointer]
    }

    /// Takes away what this recording has written.
    fn remove(&self) {
        for path in self.all() {
            let _ = std::fs::remove_file(path);
        }
    }
}

impl Recorder {
    fn lock(&self) -> std::sync::MutexGuard<'_, Stage> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// How a recording ended.
#[derive(Clone, Copy, PartialEq)]
enum How {
    /// With a click on Stop in the menu bar, which the end shows.
    Clicked,
    Otherwise,
}

/// What the UI is told when it is over.
#[derive(Clone, serde::Serialize)]
struct Done {
    /// What went wrong, or part of it.
    trouble: Option<String>,
}

#[tauri::command]
pub fn screen_recordable() -> bool {
    capture::available()
}

/// Asks for a screen or window, counts in, and records it. False when none
/// was chosen or it was called off. `screen://count` says how many seconds
/// are left, 0 once it records, and `screen://done` that it is over.
#[tauri::command]
pub async fn screen_record(app: AppHandle, options: Options) -> Result<bool, String> {
    if !capture::available() {
        return Err("recording the screen needs macOS 14 or later".into());
    }
    let off = Arc::new(AtomicBool::new(false));
    {
        let recorder = app.state::<Recorder>();
        let mut stage = recorder.lock();
        if !matches!(*stage, Stage::None) {
            return Err("the screen is being recorded already".into());
        }
        *stage = Stage::Starting(off.clone());
    }
    let started = tauri::async_runtime::spawn_blocking({
        let app = app.clone();
        move || start(&app, &options, &off)
    })
    .await
    .unwrap_or_else(|e| Err(e.to_string()));
    let recorder = app.state::<Recorder>();
    if !matches!(started, Ok(true)) {
        *recorder.lock() = Stage::None;
    }
    started
}

/// Calls off one that is counted in to.
#[tauri::command]
pub fn screen_cancel(recorder: State<'_, Recorder>) {
    if let Stage::Starting(off) = &*recorder.lock() {
        off.store(true, Ordering::Release);
    }
}

#[tauri::command]
pub fn screen_stop(app: AppHandle) {
    // Not here, where it would hold up the windows until it is written.
    std::thread::spawn(move || end(&app, How::Otherwise, true));
}

fn start(app: &AppHandle, options: &Options, off: &AtomicBool) -> Result<bool, String> {
    let (tx, rx) = mpsc::channel();
    let (opened_tx, opened_rx) = mpsc::channel();
    app.run_on_main_thread(move || {
        let _ = opened_tx.send(Picker::open(move |chosen| {
            let _ = tx.send(chosen);
        }));
    })
    .map_err(|e| e.to_string())?;
    let picker = opened_rx.recv().map_err(|_| "the picker couldn't be opened".to_string())?;
    let chosen = loop {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(chosen) => break chosen,
            Err(RecvTimeoutError::Timeout) if !off.load(Ordering::Acquire) => {}
            Err(_) => break Ok(None),
        }
    };
    let started = match chosen {
        Ok(Some(picked)) => record(app, options, off, &picked),
        Ok(None) => Ok(None),
        Err(e) => Err(format!("the picker couldn't be opened: {e}")),
    };
    match started {
        Ok(Some(mut recording)) => {
            recording.picker = Some(picker);
            show_stop(app, recording.zero);
            let ended = recording.writing.ended.clone();
            *app.state::<Recorder>().lock() = Stage::On(recording);
            let _ = app.emit("screen://count", 0);
            // It may have been over before anyone could be told.
            if ended.load(Ordering::Acquire) {
                end(app, How::Otherwise, true);
            }
            Ok(true)
        }
        other => {
            close(app, picker);
            other.map(|_| false)
        }
    }
}

fn close(app: &AppHandle, picker: Picker) {
    let _ = app.run_on_main_thread(move || picker.close());
}

/// Counts in and records what was `picked`; `None` when called `off`.
fn record(app: &AppHandle, options: &Options, off: &AtomicBool, picked: &Picked) -> Result<Option<Box<Recording>>, String> {
    let (session, on, saved) = {
        let workspace = app.state::<Workspace>();
        let inner = workspace.lock();
        (inner.session.id(), inner.session.project().on, inner.session.path().map(Path::to_path_buf))
    };
    let dir = match saved {
        Some(dir) => dir.join("recordings"),
        None => app.path().app_data_dir().map_err(|e| e.to_string())?.join("recordings"),
    };
    std::fs::create_dir_all(&dir).map_err(|e| format!("couldn't record into {}: {e}", dir.display()))?;
    let files = Files::in_folder(&dir);
    let begun = begin(app, options, off, picked, &files, session, on);
    if !matches!(begun, Ok(Some(_))) {
        files.remove();
        if options.hide {
            let _ = app.run_on_main_thread({
                let app = app.clone();
                move || show(&app)
            });
        }
    }
    begun
}

fn begin(app: &AppHandle, options: &Options, off: &AtomicBool, picked: &Picked, files: &Files, session: u64, on: Option<ShortId>) -> Result<Option<Box<Recording>>, String> {
    let size = picked.size();
    let awake = Awake::new();
    // The microphone and the screen are on before the count is over, so
    // nothing is missing at the start.
    let voice = options.voice.then(|| Beside::open(options.input.clone(), files.raw.clone())).transpose()?;
    let log = Log::start(&files.pointer, size.0, size.1, Some(picked.point())).map_err(|e| format!("couldn't write {}: {e}", files.pointer.display()))?;
    let movie = Movie::start(&files.screen, size.0, size.1, options.sound).map_err(|e| format!("couldn't write {}: {e}", files.screen.display()))?;
    let area = Arc::new(Mutex::new(None));
    let writing = Writing::start(app, movie, area.clone())?;
    let capture = Capture::start(picked, size, options.sound, writing.room(), writing.tell())?;

    let _ = app.run_on_main_thread({
        let app = app.clone();
        move || {
            let _ = app.state::<Preview>().pause();
        }
    });
    for left in (1..=COUNT).rev() {
        let _ = app.emit("screen://count", left);
        for _ in 0..10 {
            std::thread::sleep(Duration::from_millis(100));
            if off.load(Ordering::Acquire) {
                capture.stop();
                let _ = writing.stop(None);
                return Ok(None);
            }
        }
    }
    if options.hide {
        app.hide().map_err(|e| e.to_string())?;
        std::thread::sleep(TO_HIDE);
    }
    let zero = Instant::now();
    writing.begin(zero);
    if let Some(voice) = &voice {
        voice.begin(zero);
    }
    let pointer = Watching::start(log, zero, area)?;
    let hidden = options.hide;
    Ok(Some(Box::new(Recording { files: files.clone(), zero, capture, writing, voice, pointer, picker: None, hidden, session, on, _awake: awake })))
}

enum Msg {
    Got(Event),
    Zero(Instant),
    /// Ends the file then, or with none, gives it up. Answers with how long
    /// it is.
    Stop(Option<Instant>, Sender<Result<Option<f64>, String>>),
}

/// The thread that writes the picture and the computer's sound.
struct Writing {
    to: Sender<Msg>,
    /// Pictures waiting for it.
    waiting: Arc<AtomicUsize>,
    /// The system has stopped sending, or the file can't be written.
    ended: Arc<AtomicBool>,
    app: AppHandle,
}

impl Writing {
    fn start(app: &AppHandle, movie: Movie, area: Arc<Mutex<Option<Area>>>) -> Result<Writing, String> {
        let (to, rx) = mpsc::channel();
        let waiting = Arc::new(AtomicUsize::new(0));
        let ended = Arc::new(AtomicBool::new(false));
        let on_error = over(app, &ended);
        std::thread::Builder::new()
            .name("montague-screen".into())
            .spawn({
                let waiting = waiting.clone();
                move || write(&rx, movie, &waiting, &area, &on_error)
            })
            .map_err(|e| e.to_string())?;
        Ok(Writing { to, waiting, ended, app: app.clone() })
    }

    fn room(&self) -> impl Fn() -> bool + Send + Sync + 'static {
        let waiting = self.waiting.clone();
        move || waiting.load(Ordering::Acquire) < MOST_WAITING
    }

    fn tell(&self) -> impl Fn(Event) + Send + Sync + 'static {
        let (to, waiting) = (Mutex::new(self.to.clone()), self.waiting.clone());
        let on_end = over(&self.app, &self.ended);
        move |event| {
            match event {
                Event::Ended(why) => {
                    eprintln!("[screen] stopped: {why}");
                    return on_end();
                }
                Event::Picture(..) => {
                    waiting.fetch_add(1, Ordering::AcqRel);
                }
                Event::Sound(..) => {}
            }
            let _ = to.lock().unwrap_or_else(|e| e.into_inner()).send(Msg::Got(event));
        }
    }

    fn begin(&self, zero: Instant) {
        let _ = self.to.send(Msg::Zero(zero));
    }

    fn stop(&self, at: Option<Instant>) -> Result<Option<f64>, String> {
        let (tx, rx) = mpsc::channel();
        let gone = || "the recording was lost".to_string();
        self.to.send(Msg::Stop(at, tx)).map_err(|_| gone())?;
        rx.recv().map_err(|_| gone())?
    }
}

/// Ends the recording, on a thread of its own, the first time it is called.
fn over(app: &AppHandle, ended: &Arc<AtomicBool>) -> impl Fn() + Send + Sync + 'static {
    let (app, ended) = (app.clone(), ended.clone());
    move || {
        if !ended.swap(true, Ordering::AcqRel) {
            let app = app.clone();
            std::thread::spawn(move || end(&app, How::Otherwise, true));
        }
    }
}

/// Writes what comes in until it is told to stop.
fn write(rx: &Receiver<Msg>, mut movie: Movie, waiting: &AtomicUsize, area: &Mutex<Option<Area>>, on_error: &dyn Fn()) {
    let mut zero: Option<Instant> = None;
    let mut failed: Option<String> = None;
    loop {
        let msg = match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(msg) => Some(msg),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let into = |zero: Instant, at: Instant| if at >= zero { (at - zero).as_secs_f64() } else { -(zero - at).as_secs_f64() };
        let mut done = Ok(());
        match msg {
            Some(Msg::Zero(at)) => zero = Some(at),
            Some(Msg::Got(Event::Picture(at, frame, there))) => {
                waiting.fetch_sub(1, Ordering::AcqRel);
                *area.lock().unwrap_or_else(|e| e.into_inner()) = Some(there);
                if failed.is_none() {
                    // Until it starts, the last one is what it starts with.
                    done = movie.picture(zero.map_or(-1.0, |zero| into(zero, at)), frame);
                }
            }
            Some(Msg::Got(Event::Sound(at, samples))) => {
                if let Some(zero) = zero.filter(|_| failed.is_none()) {
                    done = movie.sound(into(zero, at), &samples);
                }
            }
            Some(Msg::Got(Event::Ended(_))) => {}
            Some(Msg::Stop(at, reply)) => {
                let finished = match (at.zip(zero), failed) {
                    (Some((at, zero)), None) => movie.finish(into(zero, at)).map_err(|e| format!("the recording couldn't be finished: {e}")),
                    (Some(_), Some(why)) => Err(why),
                    (None, _) => Ok(None),
                };
                let _ = reply.send(finished);
                return;
            }
            None => {}
        }
        if let Some(zero) = zero.filter(|_| failed.is_none() && done.is_ok()) {
            done = movie.fill(zero.elapsed().saturating_sub(BEHIND).as_secs_f64());
        }
        if let Err(e) = done {
            failed = Some(format!("the recording couldn't be written: {e}"));
            on_error();
        }
    }
}

/// The thread that notes where the pointer is.
struct Watching {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

impl Watching {
    fn start(mut log: Log, zero: Instant, area: Arc<Mutex<Option<Area>>>) -> Result<Watching, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let thread = std::thread::Builder::new()
            .name("montague-pointer".into())
            .spawn({
                let stop = stop.clone();
                move || {
                    let mut presses = Presses::new();
                    let mut flushed = Instant::now();
                    let mut looks = 0;
                    while !stop.load(Ordering::Acquire) {
                        let clicks = presses.since();
                        let area = *area.lock().unwrap_or_else(|e| e.into_inner());
                        let mut written = match area.and_then(|a| a.place(capture::pointer())) {
                            Some(at) => {
                                let shape = if looks % SHAPE_EVERY == 0 { capture::shape() } else { None };
                                looks = looks.wrapping_add(1);
                                log.at(zero.elapsed().as_secs_f64(), at, &clicks, shape)
                            }
                            None => Ok(()),
                        };
                        if flushed.elapsed() > Duration::from_secs(1) {
                            flushed = Instant::now();
                            written = written.and_then(|()| log.flush());
                        }
                        if let Err(e) = written {
                            return eprintln!("[screen] the pointer couldn't be written: {e}");
                        }
                        std::thread::sleep(LOOK);
                    }
                    let _ = log.flush();
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Watching { stop, thread })
    }

    fn finish(self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.thread.join();
    }
}

/// Puts Stop and the time in the menu bar.
fn show_stop(app: &AppHandle, zero: Instant) {
    let shown = app.clone();
    let _ = app.run_on_main_thread(move || {
        let app = &shown;
        let menu = MenuBuilder::new(app).text("screen_stop", "Stop Recording").separator().text("screen_discard", "Discard Recording").build();
        let tray = TrayIconBuilder::with_id(TRAY)
            .icon(stop_icon())
            .title("0:00")
            .tooltip("Stop recording")
            .show_menu_on_left_click(false)
            .on_tray_icon_event(|tray, event| {
                if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                    let app = tray.app_handle().clone();
                    std::thread::spawn(move || end(&app, How::Clicked, true));
                }
            });
        let built = menu.and_then(|menu| tray.menu(&menu).build(app));
        if let Err(e) = built {
            // Without it the way back is Montague's own window.
            eprintln!("[screen] couldn't add Stop to the menu bar: {e}");
            show(app);
        }
    });
    let app = app.clone();
    std::thread::spawn(move || {
        while matches!(&*app.state::<Recorder>().lock(), Stage::On(r) if r.zero == zero) || zero.elapsed() < Duration::from_secs(1) {
            let secs = zero.elapsed().as_secs();
            if let Some(tray) = app.tray_by_id(TRAY) {
                let _ = tray.set_title(Some(format!("{}:{:02}", secs / 60, secs % 60)));
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    });
}

/// A red dot with a white square in it.
fn stop_icon() -> Image<'static> {
    const SIDE: u32 = 36;
    let middle = f64::from(SIDE - 1) / 2.0;
    let pixels = (0..SIDE * SIDE).flat_map(|i| {
        let (x, y) = (f64::from(i % SIDE) - middle, f64::from(i / SIDE) - middle);
        let inside = (16.0 - x.hypot(y)).clamp(0.0, 1.0);
        if x.abs() < 5.0 && y.abs() < 5.0 { [255, 255, 255, 255] } else { [229, 57, 53, (inside * 255.0) as u8] }
    });
    Image::new_owned(pixels.collect(), SIDE, SIDE)
}

fn show(app: &AppHandle) {
    let _ = app.show();
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.set_focus();
    }
}

/// Stops recording and forgets it.
pub fn discard(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || end(&app, How::Otherwise, false));
}

/// Montague is closing: what was recorded so far is kept as files.
pub fn quitting(app: &AppHandle) {
    let Some(recorder) = app.try_state::<Recorder>() else { return };
    let stage = std::mem::replace(&mut *recorder.lock(), Stage::Ending);
    if let Stage::On(recording) = stage {
        let _ = finish(*recording, true);
    }
}

/// Ends the recording there is, if any. With `keep` it goes on the timeline.
fn end(app: &AppHandle, how: How, keep: bool) {
    let recorder = app.state::<Recorder>();
    let recording = {
        let mut stage = recorder.lock();
        if !matches!(*stage, Stage::On(_)) {
            return;
        }
        let Stage::On(recording) = std::mem::replace(&mut *stage, Stage::Ending) else { unreachable!("just looked") };
        *recording
    };
    let (session, on, hidden) = (recording.session, recording.on, recording.hidden);
    let shown = app.clone();
    let _ = app.run_on_main_thread(move || {
        let _ = shown.remove_tray_by_id(TRAY);
        if hidden {
            show(&shown);
        }
    });
    let (picker, finished) = finish(recording, keep);
    if let Some(picker) = picker {
        close(app, picker);
    }
    let trouble = match finished {
        Ok(Some(finished)) => match place(app, &finished, how, session, on) {
            Ok(()) => finished.trouble,
            Err(e) => Some(format!("{e}; the recording is kept at {}", finished.files.screen.display())),
        },
        Ok(None) => None,
        Err(e) => Some(e),
    };
    *recorder.lock() = Stage::None;
    let _ = app.emit("screen://done", Done { trouble });
}

struct Finished {
    files: Files,
    voice: bool,
    length: f64,
    trouble: Option<String>,
}

/// Stops everything and writes the files out, or takes them away.
fn finish(recording: Recording, keep: bool) -> (Option<Picker>, Result<Option<Finished>, String>) {
    let Recording { files, zero, capture, writing, voice, pointer, picker, .. } = recording;
    let stopped = Instant::now();
    pointer.finish();
    capture.stop();
    let written = writing.stop(keep.then_some(stopped));
    let (voice, trouble) = voice.map_or((None, None), |v| v.finish(files.voice.clone()));
    if !keep {
        files.remove();
        return (picker, Ok(None));
    }
    let finished = written.map(|length| {
        let length = length.unwrap_or_else(|| (stopped - zero).as_secs_f64());
        Some(Finished { files, voice: voice.is_some(), length, trouble })
    });
    (picker, finished)
}

/// Puts what was recorded at the end of the timeline it was started from.
fn place(app: &AppHandle, finished: &Finished, how: How, session: u64, on: Option<ShortId>) -> Result<(), String> {
    let probe = |path: &Path| decode::probe(path).map_err(|e| format!("could not read the recording: {e}"));
    let screen = probe(&finished.files.screen)?;
    let voice = finished.voice.then(|| probe(&finished.files.voice)).transpose()?;
    // Reaching for Stop isn't part of what was to be shown.
    let moments = pointer::read(&finished.files.pointer).unwrap_or_default();
    let until = match how {
        How::Clicked => pointer::set_off(&moments, finished.length),
        How::Otherwise => finished.length,
    };
    let workspace = app.state::<Workspace>();
    let mut inner = workspace.lock();
    if inner.session.id() != session || inner.session.project().on != on {
        return Err("another timeline was opened while recording".into());
    }
    inner.session.add_recording(&screen, voice.as_ref(), until, &clicks::zooms(&moments, until)).map_err(|e| e.to_string())?;
    inner.publish(app, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recordings_are_numbered_past_any_part_of_another() {
        let dir = std::env::temp_dir().join(format!("montague-screens-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let name = |f: &Files| f.screen.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(name(&Files::in_folder(&dir)), "Screen 1.mp4");
        std::fs::write(dir.join("Screen 1 voice.wav"), "").unwrap();
        std::fs::write(dir.join("Screen 2.pointer.jsonl"), "").unwrap();
        assert_eq!(name(&Files::in_folder(&dir)), "Screen 3.mp4");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
