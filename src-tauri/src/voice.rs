//! Recording a voice-over: the microphone is heard on a thread of its own
//! while the timeline plays, written to a file as it comes in, and put on an
//! audio track where it was spoken.
//!
//! [`Take`] and [`lead`] don't touch a device, so they are tested headless.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{ErrorKind, FromSample, SampleFormat, SizedSample};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::preview::{Preview, decode};
use crate::project::{ClipId, ShortId};
use crate::workspace::Workspace;

/// The UI hears how loud the microphone is this often.
const LEVELS_EVERY: Duration = Duration::from_millis(33);

/// A channel this much quieter than the loudest (in power, so 20 dB) has no
/// microphone on it, and is left out.
const UNUSED: f64 = 0.01;

/// The size of the header of a [`Take`]'s file before it is finished.
const HEADER: usize = 44;

/// Sound being recorded, kept as it comes until it is finished. That file is
/// a WAV file too, one that doesn't say how long it is, so what a crash
/// leaves can be opened.
pub struct Take {
    raw: PathBuf,
    out: BufWriter<File>,
    rate: u32,
    /// The sum of each channel's squared samples.
    power: Vec<f64>,
    frames: u64,
}

impl Take {
    /// Starts one in the folder `dir`, made if it isn't there, of
    /// interleaved sound with this many `channels`.
    pub fn start(dir: &Path, rate: u32, channels: u16) -> io::Result<Take> {
        fs::create_dir_all(dir)?;
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        Self::start_as(dir.join(format!(".recording-{}-{nanos:x}.part", std::process::id())), rate, channels)
    }

    /// Starts one that is kept at `raw` until it is finished.
    pub fn start_as(raw: PathBuf, rate: u32, channels: u16) -> io::Result<Take> {
        let mut out = BufWriter::new(OpenOptions::new().write(true).create_new(true).open(&raw)?);
        let channels = channels.max(1);
        out.write_all(b"RIFF\xff\xff\xff\xffWAVEfmt ")?;
        out.write_all(&16u32.to_le_bytes())?;
        out.write_all(&3u16.to_le_bytes())?; // Floating point
        out.write_all(&channels.to_le_bytes())?;
        out.write_all(&rate.to_le_bytes())?;
        out.write_all(&(rate * u32::from(channels) * 4).to_le_bytes())?;
        out.write_all(&(channels * 4).to_le_bytes())?;
        out.write_all(&32u16.to_le_bytes())?;
        out.write_all(b"data\xff\xff\xff\xff")?;
        Ok(Take { raw, out, rate, power: vec![0.0; usize::from(channels)], frames: 0 })
    }

    /// Has what there is so far on the disk, should Montague go down.
    pub fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }

    pub fn write(&mut self, samples: &[f32]) -> io::Result<()> {
        for frame in samples.chunks_exact(self.power.len()) {
            for (&s, power) in frame.iter().zip(&mut self.power) {
                self.out.write_all(&s.to_le_bytes())?;
                *power += f64::from(s) * f64::from(s);
            }
            self.frames += 1;
        }
        Ok(())
    }

    /// Writes it as "Voice-over 1.wav", or the first number not taken: mono,
    /// from the channels that have a voice on them. `None`, and no file, when
    /// there was only silence.
    pub fn finish(self) -> io::Result<Option<PathBuf>> {
        let mut n = 1;
        loop {
            let path = self.raw.with_file_name(format!("Voice-over {n}.wav"));
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => n += 1,
                opened => return self.finish_as(path, opened?),
            }
        }
    }

    /// Writes it to `file`, which is at `path` and is taken away again when
    /// there was only silence.
    pub fn finish_as(mut self, path: PathBuf, file: File) -> io::Result<Option<PathBuf>> {
        self.out.flush()?;
        let loudest = self.power.iter().copied().fold(0.0, f64::max);
        if loudest <= 0.0 {
            fs::remove_file(&path)?;
            return Ok(None);
        }
        let used: Vec<usize> = (0..self.power.len()).filter(|&c| self.power[c] >= loudest * UNUSED).collect();
        let written = self.mix(file, &used);
        if written.is_err() {
            let _ = fs::remove_file(&path);
        }
        written.map(|()| Some(path))
    }

    /// The average of the `used` channels, as a 24-bit WAV file.
    fn mix(&self, file: File, used: &[usize]) -> io::Result<()> {
        let mut raw = BufReader::new(File::open(&self.raw)?);
        raw.read_exact(&mut [0; HEADER])?;
        let mut out = BufWriter::new(file);
        let bytes = u32::try_from(self.frames * 3).ok().filter(|b| *b < u32::MAX - 64).ok_or_else(|| io::Error::other("the recording is too long"))?;
        // Chunks have an even length.
        let odd = bytes % 2;
        out.write_all(b"RIFF")?;
        out.write_all(&(36 + bytes + odd).to_le_bytes())?;
        out.write_all(b"WAVEfmt ")?;
        out.write_all(&16u32.to_le_bytes())?;
        out.write_all(&1u16.to_le_bytes())?; // PCM
        out.write_all(&1u16.to_le_bytes())?; // Mono
        out.write_all(&self.rate.to_le_bytes())?;
        out.write_all(&(self.rate * 3).to_le_bytes())?;
        out.write_all(&3u16.to_le_bytes())?;
        out.write_all(&24u16.to_le_bytes())?;
        out.write_all(b"data")?;
        out.write_all(&bytes.to_le_bytes())?;
        let mut frame = vec![0; self.power.len() * 4];
        for _ in 0..self.frames {
            raw.read_exact(&mut frame)?;
            let samples = frame.as_chunks::<4>().0;
            let sum: f32 = used.iter().map(|&c| f32::from_le_bytes(samples[c])).sum();
            let sample = ((sum / used.len() as f32).clamp(-1.0, 1.0) * 8_388_607.0).round() as i32;
            out.write_all(&sample.to_le_bytes()[..3])?;
        }
        if odd == 1 {
            out.write_all(&[0])?;
        }
        out.into_inner().map_err(|e| e.into_error())?.sync_all()
    }
}

impl Drop for Take {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.raw);
    }
}

/// How far into a recording timeline second `at` is, when its first sample
/// was spoken at `first`. `heard` is a moment while the timeline played and
/// the timeline second heard then; without one, `at` was when it was asked to
/// play, at `asked`.
pub fn lead(first: Instant, asked: Instant, heard: Option<(Instant, f64)>, at: f64) -> f64 {
    let (moment, time) = heard.unwrap_or((asked, at));
    let into = if moment >= first { (moment - first).as_secs_f64() } else { -(first - moment).as_secs_f64() };
    into - (time - at)
}

enum Msg {
    /// Sound from the device, and when the first of it was spoken.
    Sound(Instant, Vec<f32>),
    /// The device is gone.
    Lost(String),
    Start(PathBuf, Sender<Result<(), String>>),
    /// Ends the recording: the file, unless there was only silence, and when
    /// its first sample was spoken. Without `true` nothing is kept.
    Finish(bool, Sender<Result<Option<(PathBuf, Instant)>, String>>),
    Close,
    /// The recording it goes with starts then.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Zero(Instant),
}

/// A microphone recorded along with the screen, on a thread of its own.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) struct Beside {
    to: Sender<Msg>,
    heard: std::thread::JoinHandle<(Option<Take>, Option<String>)>,
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
impl Beside {
    /// Opens microphone `input`, or the system's own, for a recording kept at
    /// `raw` until it is finished.
    pub(crate) fn open(input: Option<String>, raw: PathBuf) -> Result<Beside, String> {
        let (to, rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::channel();
        let sound = to.clone();
        let heard = std::thread::Builder::new()
            .name("montague-voice".into())
            .spawn(move || {
                let opened = start(input.as_deref(), sound).and_then(|(stream, rate, channels)| {
                    let take = Take::start_as(raw, rate, channels).map_err(|e| format!("the voice couldn't be written: {e}"))?;
                    Ok((stream, take, rate, usize::from(channels).max(1)))
                });
                let (stream, take, rate, channels) = match opened {
                    Ok(o) => o,
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return (None, None);
                    }
                };
                let _ = ready_tx.send(Ok(()));
                let heard = beside(&rx, take, rate, channels);
                drop(stream);
                heard
            })
            .map_err(|e| e.to_string())?;
        ready_rx.recv().map_err(|_| "the microphone couldn't be opened".to_string())??;
        Ok(Beside { to, heard })
    }

    /// The recording starts at `zero`; nothing before it is kept.
    pub(crate) fn begin(&self, zero: Instant) {
        let _ = self.to.send(Msg::Zero(zero));
    }

    /// Writes it to `path`. Also what went wrong with it, if anything did;
    /// there is no file when nothing was heard.
    pub(crate) fn finish(self, path: PathBuf) -> (Option<PathBuf>, Option<String>) {
        let _ = self.to.send(Msg::Close);
        let (take, trouble) = self.heard.join().unwrap_or((None, Some("the voice was lost".into())));
        let Some(take) = take else { return (None, trouble) };
        let written = OpenOptions::new().write(true).create_new(true).open(&path).and_then(|file| take.finish_as(path, file));
        match written {
            Ok(Some(path)) => (Some(path), trouble),
            Ok(None) => (None, Some(trouble.unwrap_or_else(|| SILENT.into()))),
            Err(e) => (None, Some(format!("the voice couldn't be written: {e}"))),
        }
    }
}

/// Writes what is heard to `take` until the microphone is closed.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn beside(rx: &Receiver<Msg>, mut take: Take, rate: u32, channels: usize) -> (Option<Take>, Option<String>) {
    let mut placed = crate::screen::movie::Placed::new(rate);
    let (mut zero, mut trouble) = (None, None);
    let mut flushed = Instant::now();
    for msg in rx {
        match msg {
            Msg::Zero(at) => zero = Some(at),
            Msg::Sound(at, samples) => {
                let Some(zero) = zero.filter(|_| trouble.is_none()) else { continue };
                let into = if at >= zero { (at - zero).as_secs_f64() } else { -(zero - at).as_secs_f64() };
                let (silence, skip) = placed.put((into * f64::from(rate)).round() as i64, samples.len() / channels);
                let mut written = take.write(&vec![0.0; silence * channels]).and_then(|()| take.write(&samples[skip * channels..]));
                if flushed.elapsed() > Duration::from_secs(1) {
                    flushed = Instant::now();
                    written = written.and_then(|()| take.flush());
                }
                if let Err(e) = written {
                    trouble = Some(format!("the voice stops part way, as it couldn't be written: {e}"));
                }
            }
            Msg::Lost(why) => trouble = Some(format!("the voice stops part way: {why}")),
            Msg::Close => break,
            Msg::Start(..) | Msg::Finish(..) => {}
        }
    }
    (Some(take), trouble)
}

/// The open microphone, if any.
#[derive(Default)]
pub struct Voice(Mutex<Option<Open>>);

struct Open {
    thread: Sender<Msg>,
    /// The window it was opened from.
    window: String,
    recording: Option<Recording>,
}

/// What is being recorded over.
struct Recording {
    session: u64,
    on: Option<ShortId>,
    at: f64,
    asked: Instant,
}

impl Drop for Open {
    fn drop(&mut self) {
        let _ = self.thread.send(Msg::Close);
    }
}

impl Voice {
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Open>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[derive(serde::Serialize)]
pub struct Input {
    id: String,
    name: String,
    /// The one the system uses.
    default: bool,
}

/// The microphones there are.
#[tauri::command]
pub async fn voice_inputs() -> Result<Vec<Input>, String> {
    let host = cpal::default_host();
    let default = host.default_input_device().and_then(|d| d.id().ok());
    let devices = host.input_devices().map_err(|e| format!("couldn't list the microphones: {e}"))?;
    Ok(devices
        .filter_map(|d| {
            let id = d.id().ok()?;
            let name = d.description().map_or_else(|_| id.to_string(), |d| d.name().to_string());
            Some(Input { default: default.as_ref() == Some(&id), id: id.to_string(), name })
        })
        .collect())
}

/// Opens microphone `input`, or the system's own, in place of any already
/// open. How loud it is arrives as `voice://level`, and `voice://lost` if it
/// goes away.
#[tauri::command]
pub async fn voice_open(app: AppHandle, window: tauri::WebviewWindow, voice: State<'_, Voice>, input: Option<String>) -> Result<(), String> {
    let mut open = voice.lock();
    if open.as_ref().is_some_and(|o| o.recording.is_some()) {
        return Err("a voice-over is being recorded".into());
    }
    *open = None;
    let (tx, rx) = mpsc::channel();
    let (ready_tx, ready_rx) = mpsc::channel();
    let sound = tx.clone();
    std::thread::Builder::new()
        .name("montague-voice".into())
        .spawn(move || match start(input.as_deref(), sound) {
            Ok((stream, rate, channels)) => {
                let _ = ready_tx.send(Ok(()));
                hear(&app, &rx, rate, channels);
                drop(stream);
            }
            Err(e) => {
                let _ = ready_tx.send(Err(e));
            }
        })
        .map_err(|e| e.to_string())?;
    ready_rx.recv().map_err(|_| "the microphone couldn't be opened".to_string())??;
    *open = Some(Open { thread: tx, window: window.label().into(), recording: None });
    Ok(())
}

/// Closes the microphone, if it was opened from this window and isn't
/// recording.
#[tauri::command]
pub async fn voice_close(window: tauri::WebviewWindow, voice: State<'_, Voice>) -> Result<(), String> {
    let mut open = voice.lock();
    if open.as_ref().is_some_and(|o| o.window == window.label() && o.recording.is_none()) {
        *open = None;
    }
    Ok(())
}

/// Starts recording, and plays the timeline from second `at`.
#[tauri::command]
pub async fn voice_start(app: AppHandle, voice: State<'_, Voice>, at: f64) -> Result<(), String> {
    if !at.is_finite() || at < 0.0 {
        return Err("times must be seconds on the timeline".into());
    }
    let mut open = voice.lock();
    let open = open.as_mut().ok_or("no microphone is open")?;
    if open.recording.is_some() {
        return Err("a voice-over is being recorded already".into());
    }
    let (session, on, saved) = {
        let workspace = app.state::<Workspace>();
        let inner = workspace.lock();
        (inner.session.id(), inner.session.project().on, inner.session.path().map(Path::to_path_buf))
    };
    // With the project, once it has a place.
    let dir = match saved {
        Some(dir) => dir.join("recordings"),
        None => app.path().app_data_dir().map_err(|e| e.to_string())?.join("recordings"),
    };
    let (tx, rx) = mpsc::channel();
    let gone = || "the microphone was closed".to_string();
    open.thread.send(Msg::Start(dir, tx)).map_err(|_| gone())?;
    rx.recv().map_err(|_| gone())??;
    let asked = Instant::now();
    if let Err(e) = app.state::<Preview>().play_from(at) {
        let _ = open.thread.send(Msg::Finish(false, mpsc::channel().0));
        return Err(e);
    }
    open.recording = Some(Recording { session, on, at, asked });
    Ok(())
}

/// Stops playing and recording. With `keep` the recording goes on an audio
/// track where it was spoken, and its clip is returned.
#[tauri::command]
pub async fn voice_stop(app: AppHandle, keep: bool) -> Result<Option<ClipId>, String> {
    stop(&app, keep)
}

fn stop(app: &AppHandle, keep: bool) -> Result<Option<ClipId>, String> {
    let voice = app.state::<Voice>();
    let mut open = voice.lock();
    let Some((thread, recording)) = open.as_mut().and_then(|o| Some((&o.thread, o.recording.take()?))) else {
        return Ok(None);
    };
    let preview = app.state::<Preview>();
    let (tx, rx) = mpsc::channel();
    let gone = || "the microphone was closed".to_string();
    thread.send(Msg::Finish(keep, tx)).map_err(|_| gone())?;
    let _ = preview.pause();
    let finished = rx.recv().map_err(|_| gone())??;
    if !keep {
        return Ok(None);
    }
    let Some((path, first)) = finished else {
        return Err(SILENT.into());
    };
    let kept = |why: String| format!("{why}; the recording is kept at {}", path.display());
    let file = decode::probe(&path).map_err(|e| kept(format!("could not read the recording: {e}")))?;
    // What was heard before then was another time it played.
    let heard = preview.heard().filter(|(moment, _)| *moment >= recording.asked);
    let lead = lead(first, recording.asked, heard, recording.at);
    let workspace = app.state::<Workspace>();
    let mut inner = workspace.lock();
    if inner.session.id() != recording.session || inner.session.project().on != recording.on {
        return Err(kept("another timeline was opened while recording".into()));
    }
    let clip = inner.session.add_take(&file, recording.at, lead).map_err(|e| kept(e.to_string()))?;
    inner.publish(app, true)?;
    Ok(Some(clip))
}

const SILENT: &str = if cfg!(target_os = "macos") {
    "The microphone gave only silence. Check that it isn't muted, and that Montague may use it in System Settings › Privacy & Security › Microphone."
} else {
    "The microphone gave only silence. Check that it isn't muted, and that it is the right one."
};

/// Window `label` has gone: what was being recorded from it is kept, and its
/// microphone closed.
pub fn window_closed(app: &AppHandle, label: &str) {
    let voice = app.state::<Voice>();
    if voice.lock().as_ref().is_none_or(|o| o.window != label) {
        return;
    }
    let (app, label) = (app.clone(), label.to_string());
    std::thread::spawn(move || {
        if let Err(e) = stop(&app, true) {
            eprintln!("[voice] {e}");
        }
        let voice = app.state::<Voice>();
        let mut open = voice.lock();
        // Its panel may have opened another, back in the main window.
        if open.as_ref().is_some_and(|o| o.window == label) {
            *open = None;
        }
    });
}

/// Opens the microphone, with what it hears sent to `to`.
fn start(input: Option<&str>, to: Sender<Msg>) -> Result<(cpal::Stream, u32, u16), String> {
    let host = cpal::default_host();
    let device = match input {
        Some(id) => id.parse().ok().and_then(|id| host.device_by_id(&id)).ok_or("that microphone isn't connected")?,
        None => host.default_input_device().ok_or("there is no microphone")?,
    };
    let failed = |e: cpal::Error| match e.kind() {
        ErrorKind::PermissionDenied => "Montague isn't allowed to use the microphone".to_string(),
        _ => format!("the microphone couldn't be opened: {e}"),
    };
    let supported = device.default_input_config().map_err(failed)?;
    let config = supported.config();
    let stream = match supported.sample_format() {
        SampleFormat::I8 => listen::<i8>(&device, config, to),
        SampleFormat::I16 => listen::<i16>(&device, config, to),
        SampleFormat::I24 => listen::<cpal::I24>(&device, config, to),
        SampleFormat::I32 => listen::<i32>(&device, config, to),
        SampleFormat::U8 => listen::<u8>(&device, config, to),
        SampleFormat::U16 => listen::<u16>(&device, config, to),
        SampleFormat::F64 => listen::<f64>(&device, config, to),
        _ => listen::<f32>(&device, config, to),
    }
    .map_err(failed)?;
    stream.play().map_err(failed)?;
    Ok((stream, config.sample_rate, config.channels))
}

fn listen<T: SizedSample>(device: &cpal::Device, config: cpal::StreamConfig, to: Sender<Msg>) -> Result<cpal::Stream, cpal::Error>
where
    f32: FromSample<T>,
{
    let lost = to.clone();
    device.build_input_stream::<T, _, _>(
        config,
        move |data, info| {
            let ts = info.timestamp();
            let ago = ts.callback.checked_duration_since(ts.capture).unwrap_or_default();
            let now = Instant::now();
            let samples = data.iter().map(|&s| f32::from_sample_(s)).collect();
            let _ = to.send(Msg::Sound(now.checked_sub(ago).unwrap_or(now), samples));
        },
        move |e| match e.kind() {
            // It carries on.
            ErrorKind::Xrun | ErrorKind::RealtimeDenied | ErrorKind::DeviceChanged => eprintln!("[voice] {e}"),
            _ => {
                let _ = lost.send(Msg::Lost(format!("the microphone stopped: {e}")));
            }
        },
        None,
    )
}

/// Listens until the microphone is closed.
fn hear(app: &AppHandle, rx: &Receiver<Msg>, rate: u32, channels: u16) {
    let mut take: Option<Take> = None;
    let mut first: Option<Instant> = None;
    let mut failed: Option<String> = None;
    let mut peak = 0f32;
    let mut told = Instant::now();
    loop {
        match rx.recv_timeout(LEVELS_EVERY) {
            Ok(Msg::Sound(at, samples)) => {
                peak = samples.iter().fold(peak, |p, s| p.max(s.abs()));
                if let Some(t) = take.as_mut()
                    && failed.is_none()
                {
                    first.get_or_insert(at);
                    if let Err(e) = t.write(&samples) {
                        let why = format!("the recording couldn't be written: {e}");
                        let _ = app.emit("voice://lost", &why);
                        failed = Some(why);
                    }
                }
            }
            Ok(Msg::Lost(why)) => {
                let _ = app.emit("voice://lost", why);
            }
            Ok(Msg::Start(dir, reply)) => {
                (first, failed) = (None, None);
                let started = Take::start(&dir, rate, channels).map(|t| take = Some(t));
                let _ = reply.send(started.map_err(|e| format!("couldn't record into {}: {e}", dir.display())));
            }
            Ok(Msg::Finish(keep, reply)) => {
                let finished = match take.take().filter(|_| keep) {
                    Some(t) => t.finish().map(|path| path.zip(first)).map_err(|e| failed.take().unwrap_or_else(|| format!("the recording couldn't be written: {e}"))),
                    None => Ok(None),
                };
                let _ = reply.send(finished);
            }
            Ok(Msg::Close) | Err(RecvTimeoutError::Disconnected) => return,
            Ok(Msg::Zero(_)) => {}
            Err(RecvTimeoutError::Timeout) => {}
        }
        if told.elapsed() >= LEVELS_EVERY {
            told = Instant::now();
            let _ = app.emit("voice://level", std::mem::take(&mut peak));
        }
    }
}
