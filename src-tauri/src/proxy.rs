//! Proxies: small, all-intra copies of video files that the preview decodes
//! instead of the originals. Every frame is a keyframe, so a seek anywhere,
//! backward included, decodes one small frame rather than a whole group of
//! pictures. Export always reads the originals.
//!
//! Proxies live in a cache folder, named from the original's path, size and
//! modification time, so a changed file gets a new proxy and unsaved projects
//! can use them too. Independent of Tauri; the app wires the events up.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};

use ffmpeg_next as ffmpeg;
use ffmpeg::format::Pixel;
use ffmpeg::software::scaling;
use ffmpeg::{Dictionary, Packet, Rational, codec, encoder, format, frame};

use crate::preview::decode::{self, Media};

/// Proxy picture height. Files no taller than this aren't proxied.
pub const PROXY_HEIGHT: u32 = 540;

/// Proxy timestamps are in 1/90,000 s, fine enough for any frame rate.
const TIME_BASE: i32 = 90_000;

#[derive(Debug)]
pub enum ProxyError {
    NoEncoder,
    Cancelled,
    Ffmpeg(ffmpeg::Error),
    Io(std::io::Error),
}

impl fmt::Display for ProxyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProxyError::NoEncoder => f.write_str("FFmpeg has no H.264 encoder"),
            ProxyError::Cancelled => f.write_str("cancelled"),
            ProxyError::Ffmpeg(e) => write!(f, "FFmpeg: {e}"),
            ProxyError::Io(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for ProxyError {}

impl From<ffmpeg::Error> for ProxyError {
    fn from(e: ffmpeg::Error) -> Self {
        ProxyError::Ffmpeg(e)
    }
}

impl From<std::io::Error> for ProxyError {
    fn from(e: std::io::Error) -> Self {
        ProxyError::Io(e)
    }
}

/// The proxy's file name for `original`: its stem plus a hash of its path,
/// size and modification time. `None` if the file can't be read.
pub fn cache_name(original: &Path) -> Option<String> {
    Some(format!("{}.mp4", crate::index::cache_key(original)?))
}

/// Writes an all-intra proxy of `original`'s picture to `out`, at most
/// [`PROXY_HEIGHT`] tall, with the original's frame times. `progress` gets
/// the fraction done and returns false to cancel. Written under a temporary
/// name and renamed when complete.
pub fn make(original: &Path, out: &Path, progress: &mut dyn FnMut(f64) -> bool) -> Result<(), ProxyError> {
    let partial = out.with_extension("mp4.part");
    let result = write(original, &partial, progress);
    match result {
        Ok(()) => Ok(std::fs::rename(&partial, out)?),
        Err(e) => {
            let _ = std::fs::remove_file(&partial);
            Err(e)
        }
    }
}

fn write(original: &Path, path: &Path, progress: &mut dyn FnMut(f64) -> bool) -> Result<(), ProxyError> {
    decode::init()?;
    let (mut media, info) = Media::open(original)?;
    let height = PROXY_HEIGHT.min(info.height) & !1;
    let width = ((f64::from(info.width) * f64::from(height) / f64::from(info.height)).round() as u32 & !1).max(2);
    let nominal = (media.frame_duration() * f64::from(TIME_BASE)).round().max(1.0) as i64;
    // The first frame says how the picture's colours and pixels are meant,
    // which the proxy must say too: it is smaller, so a player's guess from
    // its size would pick another colour matrix.
    let mut pending = media.next_frame()?;
    let Some(first) = pending.as_ref() else { return Err(ProxyError::Ffmpeg(ffmpeg::Error::StreamNotFound)) };
    let look = Look::of(&first.frame);

    let codec = encoder::find_by_name("libx264").or_else(|| encoder::find(codec::Id::H264)).ok_or(ProxyError::NoEncoder)?;
    let mut octx = format::output_as(path, "mp4")?;
    let global_header = octx.format().flags().contains(format::Flags::GLOBAL_HEADER);
    let index = octx.add_stream(codec)?.index();
    let mut video = codec::context::Context::new_with_codec(codec).encoder().video()?;
    video.set_width(width);
    video.set_height(height);
    video.set_format(Pixel::YUV420P);
    video.set_time_base(Rational(1, TIME_BASE));
    // Every frame a keyframe, none reordered.
    video.set_gop(1);
    video.set_max_b_frames(0);
    video.set_colorspace(look.space);
    video.set_color_range(look.range);
    if let Some(sar) = look.sar {
        video.set_aspect_ratio(sar);
    }
    if global_header {
        video.set_flags(codec::Flags::GLOBAL_HEADER);
    }
    let mut options = Dictionary::new();
    options.set("preset", "veryfast");
    options.set("tune", "fastdecode");
    options.set("crf", "20");
    let mut video = video.open_with(options)?;
    octx.stream_mut(index).ok_or(ffmpeg::Error::StreamNotFound)?.set_parameters(&video);
    octx.write_header()?;
    let stream_tb = octx.stream(index).ok_or(ffmpeg::Error::StreamNotFound)?.time_base();

    let mut packet = Packet::empty();
    let mut drain = |video: &mut encoder::Video, octx: &mut format::context::Output| -> Result<(), ffmpeg::Error> {
        while video.receive_packet(&mut packet).is_ok() {
            if packet.duration() <= 0 {
                packet.set_duration(nominal);
            }
            packet.set_stream(index);
            packet.rescale_ts(Rational(1, TIME_BASE), stream_tb);
            packet.write_interleaved(octx)?;
        }
        Ok(())
    };

    let mut scaler: Option<(Pixel, u32, u32, scaling::Context)> = None;
    let mut out = frame::Video::new(Pixel::YUV420P, width, height);
    let mut last_pts = i64::MIN;
    while let Some(d) = match pending.take() {
        Some(d) => Some(d),
        None => media.next_frame()?,
    } {
        let (format, w, h) = (d.frame.format(), d.frame.width(), d.frame.height());
        if !matches!(&scaler, Some((f, a, b, _)) if *f == format && *a == w && *b == h) {
            let ctx = scaling::Context::get(format, w, h, Pixel::YUV420P, width, height, scaling::Flags::BICUBIC)?;
            scaler = Some((format, w, h, ctx));
        }
        let (.., ctx) = scaler.as_mut().expect("set above");
        ctx.run(&d.frame, &mut out)?;
        // Same times as the original, so the preview can swap one for the
        // other; strictly increasing, as the muxer requires.
        let pts = ((d.time * f64::from(TIME_BASE)).round() as i64).max(last_pts.saturating_add(1));
        last_pts = pts;
        out.set_pts(Some(pts));
        out.set_color_space(look.space);
        out.set_color_range(look.range);
        video.send_frame(&out)?;
        drain(&mut video, &mut octx)?;
        if !progress((d.time / media.duration.max(1e-9)).clamp(0.0, 1.0)) {
            return Err(ProxyError::Cancelled);
        }
    }
    video.send_eof()?;
    drain(&mut video, &mut octx)?;
    octx.write_trailer()?;
    Ok(())
}

/// How a picture's colours and pixels are to be read.
struct Look {
    space: ffmpeg::color::Space,
    range: ffmpeg::color::Range,
    /// Pixel aspect ratio, when not square.
    sar: Option<Rational>,
}

impl Look {
    fn of(frame: &frame::Video) -> Look {
        use ffmpeg::color::{Range, Space};
        let space = match frame.color_space() {
            s @ (Space::BT709 | Space::BT470BG | Space::SMPTE170M) => s,
            // Unspecified: the guess the preview makes for the original.
            _ if frame.height() < 720 => Space::SMPTE170M,
            _ => Space::BT709,
        };
        // Scaling a full-range "J" format to plain 4:2:0 converts it to
        // limited range; other full-range pictures keep their values.
        let full = frame.color_range() == Range::JPEG && !matches!(frame.format(), Pixel::YUVJ420P | Pixel::YUVJ422P | Pixel::YUVJ444P);
        let sar = frame.aspect_ratio();
        let sar = (sar.numerator() > 0 && sar.denominator() > 0 && sar.numerator() != sar.denominator()).then_some(sar);
        Look { space, range: if full { Range::JPEG } else { Range::MPEG }, sar }
    }
}

/// Where a file's proxy stands.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum Status {
    Queued,
    Building { fraction: f64 },
    Ready,
    /// Small enough to preview as is.
    NotNeeded,
    Failed { error: String },
}

/// A change in a file's proxy status.
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub original: PathBuf,
    #[serde(flatten)]
    pub status: Status,
}

struct State {
    status: HashMap<PathBuf, Status>,
    /// Where the ready proxies are, by original.
    ready: HashMap<PathBuf, PathBuf>,
    queue: VecDeque<PathBuf>,
    stopped: bool,
}

/// The proxies in a cache folder and a worker that builds missing ones, one
/// at a time, in the order asked for.
pub struct Proxies {
    dir: PathBuf,
    state: Mutex<State>,
    wake: Condvar,
    on_event: Box<dyn Fn(Event) + Send + Sync>,
}

impl Proxies {
    /// Starts the worker. `on_event` hears about every status change, on the
    /// worker's thread.
    pub fn start(dir: PathBuf, on_event: impl Fn(Event) + Send + Sync + 'static) -> Arc<Proxies> {
        let proxies = Arc::new(Proxies {
            dir,
            state: Mutex::new(State { status: HashMap::new(), ready: HashMap::new(), queue: VecDeque::new(), stopped: false }),
            wake: Condvar::new(),
            on_event: Box::new(on_event),
        });
        let worker = proxies.clone();
        std::thread::Builder::new()
            .name("montague-proxies".into())
            .spawn(move || worker.run())
            .expect("spawn the proxy worker");
        proxies
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set(&self, original: &Path, status: Status) {
        self.lock().status.insert(original.to_path_buf(), status.clone());
        (self.on_event)(Event { original: original.to_path_buf(), status });
    }

    /// Queues a proxy for `original` unless it has one or is on its way.
    pub fn request(&self, original: &Path) {
        let mut state = self.lock();
        match state.status.get(original) {
            Some(Status::Queued | Status::Building { .. } | Status::Ready | Status::NotNeeded) => return,
            Some(Status::Failed { .. }) | None => {}
        }
        state.status.insert(original.to_path_buf(), Status::Queued);
        state.queue.push_back(original.to_path_buf());
        drop(state);
        self.wake.notify_one();
        (self.on_event)(Event { original: original.to_path_buf(), status: Status::Queued });
    }

    /// The proxy to preview `original` from, once it is ready. Cheap enough
    /// to ask for every frame. A file changed since its proxy was made still
    /// gets the old proxy until the app restarts.
    pub fn lookup(&self, original: &Path) -> Option<PathBuf> {
        self.lock().ready.get(original).cloned()
    }

    /// Every file's status, for a UI that starts after events were sent.
    pub fn statuses(&self) -> Vec<Event> {
        self.lock().status.iter().map(|(original, status)| Event { original: original.clone(), status: status.clone() }).collect()
    }

    /// Stops the worker after the proxy it is building (which is cancelled).
    pub fn stop(&self) {
        self.lock().stopped = true;
        self.wake.notify_all();
    }

    fn run(&self) {
        loop {
            let original = {
                let mut state = self.lock();
                loop {
                    if state.stopped {
                        return;
                    }
                    if let Some(next) = state.queue.pop_front() {
                        break next;
                    }
                    state = self.wake.wait(state).unwrap_or_else(|e| e.into_inner());
                }
            };
            let (status, proxy) = match self.build(&original) {
                Ok(Some(proxy)) => (Status::Ready, Some(proxy)),
                Ok(None) => (Status::NotNeeded, None),
                Err(error) => (Status::Failed { error }, None),
            };
            if let Some(proxy) = proxy {
                self.lock().ready.insert(original.clone(), proxy);
            }
            self.set(&original, status);
        }
    }

    /// Makes `original`'s proxy if it needs one, and says where it is.
    fn build(&self, original: &Path) -> Result<Option<PathBuf>, String> {
        let name = cache_name(original).ok_or("can't read the file")?;
        let out = self.dir.join(name);
        if out.exists() {
            return Ok(Some(out));
        }
        // Recordings of the screen are made to be decoded as they are, and
        // small writing on them has to be readable (see screen/movie.rs).
        if crate::screen::pointer::beside(original).exists() {
            return Ok(None);
        }
        let probe = decode::probe(original).map_err(|e| e.to_string())?;
        if !probe.has_video || probe.height <= PROXY_HEIGHT {
            return Ok(None);
        }
        std::fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        self.set(original, Status::Building { fraction: 0.0 });
        let mut reported = 0.0;
        let result = make(original, &out, &mut |fraction| {
            // Report every 2% so a long file doesn't flood the UI.
            if fraction - reported >= 0.02 {
                reported = fraction;
                self.set(original, Status::Building { fraction });
            }
            !self.lock().stopped
        });
        result.map(|()| Some(out)).map_err(|e| e.to_string())
    }
}
