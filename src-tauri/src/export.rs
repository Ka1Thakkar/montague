//! Renders the timeline to a video or sound file: the same picture the
//! preview shows, at the project's size or another, and the same sound mix.
//! Independent of Tauri, so it is tested headless.
//!
//! A timeline with clips to blend, move or resize is drawn by the preview's
//! own renderer. One where every frame is a single clip fitted in the frame
//! only needs scaling, which works without a GPU.
//!
//! The file is written under a temporary name next to the destination and
//! renamed only once it is complete, so a cancelled or failed export never
//! leaves a broken file where the user expects their video.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ffmpeg_next as ffmpeg;
use ffmpeg::format::{Pixel, Sample, sample};
use ffmpeg::software::scaling;
use ffmpeg::{ChannelLayout, Dictionary, Packet, Rational, codec, encoder, format, frame};

use crate::screen::pointer;
use crate::lufs::{Limiter, Meter};
use crate::preview::audio::AudioSource;
use crate::preview::timeline_audio::TimelineAudio;
use crate::preview::timeline_video::TimelineVideo;
use crate::preview::renderer::Compositor;
use crate::preview::{Picture, VideoFrame, decode};
use crate::project::time::FLICKS_PER_SECOND;
use crate::project::{Placement, Project, Rate, Time, TrackKind};

const SAMPLE_RATE: u32 = 48_000;
const CHANNELS: u16 = 2;
const AUDIO_BIT_RATE: usize = 192_000;
const MP3_BIT_RATE: usize = 256_000;
/// The highest true peak when the loudness is set, dBTP: compressing the
/// sound can raise it a little.
const CEILING_DB: f64 = -1.0;
/// The most quiet sound is turned up, decibels, so hiss isn't made a roar.
const MOST_UP_DB: f64 = 24.0;
/// The most it is turned up for what limiting its peaks took away.
const MOST_MADE_UP_DB: f64 = 6.0;
/// How near the loudness asked for is near enough, LU, and how many times to
/// listen again to get there.
const NEAR_LU: f64 = 0.2;
const AGAIN: u32 = 3;
/// The shorter side of the biggest and smallest pictures written.
const SIDES: std::ops::RangeInclusive<u32> = 16..=4320;
/// The most pixels on the longer side.
const LONGEST: u32 = 16_384;

#[derive(Debug)]
pub enum ExportError {
    /// The timeline has nothing on it.
    Empty,
    /// Nothing is left between the start and end asked for.
    EmptyRange,
    /// Too big or too small a picture.
    BadSize(u32),
    /// No encoder for the format in this FFmpeg build.
    NoEncoder(&'static str),
    /// The output is one of the project's own media files.
    WouldOverwriteSource(PathBuf),
    Cancelled,
    /// A LUT can't be read, and why.
    Lut(String),
    /// The layers couldn't be drawn.
    Draw(String),
    Ffmpeg(ffmpeg::Error),
    Io(std::io::Error),
}

impl fmt::Display for ExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExportError::Empty => f.write_str("the timeline is empty"),
            ExportError::EmptyRange => f.write_str("there is nothing on the timeline in that range"),
            ExportError::BadSize(side) => write!(f, "the picture can't be {side} pixels on its shorter side"),
            ExportError::NoEncoder(what) => write!(f, "FFmpeg has no {what} encoder"),
            ExportError::WouldOverwriteSource(p) => {
                write!(f, "{} is used in the project, so the export can't replace it", p.display())
            }
            ExportError::Cancelled => f.write_str("export cancelled"),
            ExportError::Lut(e) => f.write_str(e),
            ExportError::Draw(e) => write!(f, "couldn't draw the picture: {e}"),
            ExportError::Ffmpeg(e) => write!(f, "FFmpeg: {e}"),
            ExportError::Io(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for ExportError {}

impl From<ffmpeg::Error> for ExportError {
    fn from(e: ffmpeg::Error) -> Self {
        ExportError::Ffmpeg(e)
    }
}

impl From<std::io::Error> for ExportError {
    fn from(e: std::io::Error) -> Self {
        ExportError::Io(e)
    }
}

/// What kind of file to write.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Format {
    /// H.264 and AAC in an MP4, which plays anywhere.
    #[default]
    H264,
    /// HEVC and AAC in an MP4: smaller, but older players can't open it.
    Hevc,
    /// ProRes 422 and uncompressed sound in a MOV, for editing further.
    ProRes,
    /// Only the sound: AAC.
    M4a,
    Mp3,
    /// Uncompressed, 24 bits.
    Wav,
}

impl Format {
    const ALL: [Format; 6] = [Format::H264, Format::Hevc, Format::ProRes, Format::M4a, Format::Mp3, Format::Wav];

    /// The formats this FFmpeg build has encoders for.
    pub fn available() -> Vec<Format> {
        if decode::init().is_err() {
            return Vec::new();
        }
        let can = |f: &Format| f.sound_encoder().is_some() && (!f.has_picture() || f.picture_encoder().is_some());
        Self::ALL.into_iter().filter(can).collect()
    }

    fn has_picture(self) -> bool {
        matches!(self, Format::H264 | Format::Hevc | Format::ProRes)
    }

    fn uncompressed_sound(self) -> bool {
        matches!(self, Format::ProRes | Format::Wav)
    }

    fn muxer(self) -> &'static str {
        match self {
            Format::H264 | Format::Hevc => "mp4",
            Format::ProRes => "mov",
            Format::M4a => "ipod",
            Format::Mp3 => "mp3",
            Format::Wav => "wav",
        }
    }

    /// What its files' names end in.
    pub fn extension(self) -> &'static str {
        match self {
            Format::H264 | Format::Hevc => "mp4",
            Format::ProRes => "mov",
            Format::M4a => "m4a",
            Format::Mp3 => "mp3",
            Format::Wav => "wav",
        }
    }

    fn codec_name(self) -> &'static str {
        match self {
            Format::Hevc => "HEVC",
            Format::ProRes => "ProRes",
            _ => "H.264",
        }
    }

    fn sound_codec_name(self) -> &'static str {
        match self {
            Format::Mp3 => "MP3",
            f if f.uncompressed_sound() => "PCM",
            _ => "AAC",
        }
    }

    fn picture_encoder(self) -> Option<(ffmpeg::Codec, String)> {
        match self {
            Format::Hevc => find(&["libx265", "hevc_videotoolbox"], Some(codec::Id::HEVC)),
            Format::ProRes => find(&["prores_ks"], None),
            _ => find(&["libx264", "h264_videotoolbox"], Some(codec::Id::H264)),
        }
    }

    fn sound_encoder(self) -> Option<(ffmpeg::Codec, String)> {
        match self {
            Format::Mp3 => find(&["libmp3lame"], None),
            f if f.uncompressed_sound() => find(&["pcm_s24le"], None),
            _ => find(&[], Some(codec::Id::AAC)),
        }
    }
}

/// The first of the `named` encoders there is, or else any for `id`.
fn find(named: &[&str], id: Option<codec::Id>) -> Option<(ffmpeg::Codec, String)> {
    let named = named.iter().find_map(|name| encoder::find_by_name(name));
    named.or_else(|| id.and_then(encoder::find)).map(|c| (c, c.name().to_string()))
}

/// How good the picture is, against how big the file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Quality {
    /// Hard to tell from the original.
    #[default]
    High,
    Good,
    Small,
}

impl Quality {
    fn pick<T>(self, high: T, good: T, small: T) -> T {
        match self {
            Quality::High => high,
            Quality::Good => good,
            Quality::Small => small,
        }
    }
}

/// What to write. The default is the whole timeline at the project's size, as
/// a high quality MP4.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Options {
    pub format: Format,
    pub quality: Quality,
    /// The picture's shorter side in pixels, such as 1080, keeping its shape;
    /// the project's own size when not given.
    pub short_side: Option<u32>,
    /// Where on the timeline to start and end, in seconds.
    pub from: Option<f64>,
    pub to: Option<f64>,
    pub subtitles: SubtitlesOut,
    pub loudness: Loudness,
}

/// How loud the whole of it is made.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Loudness {
    /// As it is on the timeline.
    #[default]
    AsMixed,
    /// What video and music sites play at.
    Online,
    Podcast,
    /// European television's.
    Tv,
}

impl Loudness {
    /// In LUFS.
    fn target(self) -> Option<f64> {
        match self {
            Loudness::AsMixed => None,
            Loudness::Online => Some(-14.0),
            Loudness::Podcast => Some(-16.0),
            Loudness::Tv => Some(-23.0),
        }
    }
}

/// Where the subtitles go.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SubtitlesOut {
    /// Into the picture, unless their track is hidden.
    #[default]
    AsShown,
    Off,
    /// Into the picture, for everyone to see.
    Picture,
    /// Into an `.srt` file beside the video, for viewers to turn on.
    File,
}

/// The subtitles file that goes with the video `out`.
pub fn subtitles_path(out: &Path) -> PathBuf {
    out.with_extension("srt")
}

/// The shorts of `project` that have something on them, each as the project
/// with it open, and the file in `dir` it goes to: its own name, without what
/// a file's can't have, and a number where two would be the same.
pub fn shorts(project: &Project, dir: &Path, format: Format) -> Vec<(Project, PathBuf)> {
    let mut taken: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for short in project.shorts.iter().filter(|s| !s.thumbnail) {
        let mut p = project.clone();
        if p.open(Some(short.id)).is_err() || p.duration() <= Time::ZERO {
            continue;
        }
        let clean: String = short.name.chars().map(|c| if c.is_control() || "\\/:*?\"<>|".contains(c) { '-' } else { c }).collect();
        // A leading dot would hide it.
        let clean = clean.trim().trim_start_matches('.').trim_end_matches('.');
        let clean = if clean.is_empty() { "Short" } else { clean };
        let free = |name: &String| !taken.contains(&name.to_lowercase());
        let name = std::iter::once(clean.to_string()).chain((2..).map(|n| format!("{clean} {n}"))).find(free).expect("there are more numbers than shorts");
        taken.push(name.to_lowercase());
        // Not `with_extension`, which takes what follows a dot in the name.
        out.push((p, dir.join(format!("{name}.{}", format.extension()))));
    }
    out
}

/// What was written.
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Exported {
    pub path: PathBuf,
    /// The subtitles file beside it, if any.
    pub subtitles: Option<PathBuf>,
    /// Pictures written, and their size; zero for only sound.
    pub frames: u64,
    pub width: u32,
    pub height: u32,
    /// The encoder used, e.g. `libx264`.
    pub encoder: String,
}

/// Renders `project` to `out` as `options` say. `progress` gets the fraction done
/// (0 to 1) as it goes and returns false to cancel.
pub fn export(mut project: Arc<Project>, out: &Path, options: &Options, progress: &mut dyn FnMut(f64) -> bool) -> Result<Exported, ExportError> {
    decode::init()?;
    let duration = project.duration();
    if duration.0 <= 0 {
        return Err(ExportError::Empty);
    }
    if let Some(side) = options.short_side {
        let (w, h) = (project.settings.width, project.settings.height);
        let long = f64::from(w.max(h)) / f64::from(w.min(h)) * f64::from(side);
        if !SIDES.contains(&side) || long > f64::from(LONGEST) {
            return Err(ExportError::BadSize(side));
        }
    }
    let same = |a: &Path, b: &Path| match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    };
    if let Some(m) = project.media.values().find(|m| same(&m.path, out)) {
        return Err(ExportError::WouldOverwriteSource(m.path.clone()));
    }
    crate::preview::lut::check(&project).map_err(ExportError::Lut)?;
    crate::preview::cutout::check(&project).map_err(ExportError::Draw)?;
    let mut subtitles = None;
    if options.subtitles == SubtitlesOut::File {
        let span = Span::of(&project, options)?;
        subtitles = Some(crate::project::subtitles::srt(&project, span.start, span.end)).filter(|s| !s.is_empty());
    }
    if options.subtitles != SubtitlesOut::AsShown && project.subtitles().is_some() {
        for t in Arc::make_mut(&mut project).tracks.iter_mut().filter(|t| t.subtitles.is_some()) {
            t.hidden = options.subtitles != SubtitlesOut::Picture;
        }
    }
    let partial = partial_path(out);
    let result = write(project, &partial, options, progress);
    match result {
        Ok(mut exported) => {
            if let Some(text) = subtitles {
                let path = subtitles_path(out);
                let partial = partial_path(&path);
                std::fs::write(&partial, text).and_then(|()| std::fs::rename(&partial, &path))?;
                exported.subtitles = Some(path);
            }
            std::fs::rename(&partial, out)?;
            exported.path = out.to_path_buf();
            Ok(exported)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&partial);
            Err(e)
        }
    }
}

/// `Talk.mp4` is written as `.Talk.mp4.part` until it is complete.
fn partial_path(out: &Path) -> PathBuf {
    let name = out.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "export.mp4".into());
    out.with_file_name(format!(".{name}.part"))
}

fn write(mut project: Arc<Project>, path: &Path, options: &Options, progress: &mut dyn FnMut(f64) -> bool) -> Result<Exported, ExportError> {
    let rate = project.settings.rate;
    let span = Span::of(&project, options)?;
    let (width, height) = size(&project, options.short_side);
    // Drawn at the size it is written, so titles stay sharp.
    if (width, height) != (project.settings.width, project.settings.height) {
        let settings = &mut Arc::make_mut(&mut project).settings;
        (settings.width, settings.height) = (width, height);
    }

    // Listening through it first is most of the work when there is no picture.
    let listening = match (options.loudness.target(), options.format.has_picture()) {
        (None, _) => 0.0,
        (Some(_), true) => 0.05,
        (Some(_), false) => 0.5,
    };
    let gain = match options.loudness.target() {
        Some(target) => gain_to(&project, &span, target, &mut |f| progress(f * listening))?,
        None => None,
    };
    let progress = &mut |f: f64| progress(listening + f * (1.0 - listening));

    let mut octx = format::output_as(path, options.format.muxer())?;
    let mut picture = match options.format.has_picture() {
        true => Some(PictureOut::new(&mut octx, options, width, height, rate)?),
        false => None,
    };
    let mut sound = SoundOut::new(&mut octx, project.clone(), options.format, &span, gain)?;
    let mut header = Dictionary::new();
    if options.format.muxer() != "wav" && options.format.muxer() != "mp3" {
        header.set("movflags", "+faststart");
    }
    octx.write_header_with(header)?;

    let mut index: u64 = 0;
    // Sound up to the end of the frames so far, level with the picture so
    // the muxer can interleave without buffering the whole file.
    let until = |index: u64| (i128::from(index) * i128::from(rate.den) * i128::from(SAMPLE_RATE) / i128::from(rate.num)) as i64;
    if let Some(picture) = &mut picture {
        let mut painter = Painter::new(&project, width, height);
        let mut pictures = TimelineVideo::new(project);
        // The middle of the frame, clear of rounding.
        let start = (span.start + Time(rate.frame().0 / 2)).as_secs_f64();
        let mut shown = pictures.seek(start, &|| false)?;
        while let Some(s) = shown {
            if index >= span.frames {
                break;
            }
            painter.paint(s.picture, &mut picture.frame)?;
            picture.send(index as i64, &mut octx)?;
            index += 1;
            sound.encode(until(index), false, &mut octx)?;
            if !progress(index as f64 / span.frames as f64) {
                return Err(ExportError::Cancelled);
            }
            shown = pictures.next(None)?;
        }
    } else {
        // Every so often is enough to say how far along it is.
        while index < span.frames {
            index = (index + 30).min(span.frames);
            sound.encode(until(index), false, &mut octx)?;
            if !progress(index as f64 / span.frames as f64) {
                return Err(ExportError::Cancelled);
            }
        }
    }
    sound.encode(sound.total, true, &mut octx)?;
    if let Some(picture) = &mut picture {
        picture.finish(&mut octx)?;
    }
    sound.finish(&mut octx)?;
    octx.write_trailer()?;
    let (width, height, frames, encoder) = match picture {
        Some(p) => (width, height, index, p.name),
        None => (0, 0, 0, sound.name),
    };
    Ok(Exported { path: path.to_path_buf(), subtitles: None, frames, width, height, encoder })
}

/// The part of the timeline to write.
struct Span {
    start: Time,
    end: Time,
    frames: u64,
}

impl Span {
    fn of(project: &Project, options: &Options) -> Result<Self, ExportError> {
        let rate = project.settings.rate;
        let duration = project.duration();
        // Far past any timeline, and nowhere near overflowing.
        let frame = |t: f64| Time::from_frames((t.clamp(0.0, 1e6) * rate.fps()).round() as i64, rate);
        let start = options.from.map_or(Time::ZERO, frame);
        let end = options.to.map_or(duration, frame).min(duration);
        if end <= start {
            return Err(ExportError::EmptyRange);
        }
        let frames = ((end - start).0 + rate.frame().0 - 1).div_euclid(rate.frame().0) as u64;
        Ok(Self { start, end, frames })
    }

    /// How many samples of sound it has.
    fn samples(&self) -> i64 {
        (i128::from((self.end - self.start).0) * i128::from(SAMPLE_RATE) / i128::from(FLICKS_PER_SECOND)) as i64
    }
}

/// The timeline's sound from the start of a span, made louder or quieter by a
/// gain, with its peaks kept down, when one is given.
struct Mix {
    sound: TimelineAudio,
    level: Option<(f32, Limiter)>,
    ended: bool,
}

impl Mix {
    fn new(project: Arc<Project>, span: &Span, gain: Option<f64>) -> Result<Self, ExportError> {
        let mut sound = TimelineAudio::new(project, SAMPLE_RATE, CHANNELS);
        sound.seek(span.start.as_secs_f64())?;
        let limiter = || Limiter::new(from_db(CEILING_DB), SAMPLE_RATE, CHANNELS);
        Ok(Self { sound, level: gain.map(|g| (g as f32, limiter())), ended: false })
    }

    /// Appends the next of it to `out`; false at the end.
    fn read(&mut self, out: &mut Vec<f32>) -> Result<bool, ExportError> {
        let Some((gain, limiter)) = &mut self.level else { return Ok(self.sound.read(out)?) };
        if self.ended {
            return Ok(false);
        }
        let mut sound = Vec::new();
        self.ended = !self.sound.read(&mut sound)?;
        sound.iter_mut().for_each(|s| *s *= *gain);
        limiter.push(&sound, out);
        if self.ended {
            limiter.finish(out);
        }
        Ok(true)
    }
}

fn from_db(db: f64) -> f64 {
    10f64.powf(db / 20.0)
}

/// What to multiply the sound of `span` by for it to be `target` LUFS once
/// its peaks are kept down; `None` when there is nothing to hear.
fn gain_to(project: &Arc<Project>, span: &Span, target: f64, progress: &mut dyn FnMut(f64) -> bool) -> Result<Option<f64>, ExportError> {
    let mut listen = |gain: Option<f64>, from: f64, to: f64| -> Result<Meter, ExportError> {
        let mut mix = Mix::new(project.clone(), span, gain)?;
        let mut meter = Meter::new(SAMPLE_RATE, CHANNELS);
        let total = span.samples() as usize * usize::from(CHANNELS);
        let (mut heard, mut sound, mut more) = (0, Vec::new(), true);
        while more && heard < total {
            more = mix.read(&mut sound)?;
            sound.truncate(total - heard);
            meter.push(&sound);
            heard += sound.len();
            sound.clear();
            if !progress(from + (to - from) * heard as f64 / total as f64) {
                return Err(ExportError::Cancelled);
            }
        }
        Ok(meter)
    };
    let as_mixed = listen(None, 0.0, 1.0 / f64::from(1 + AGAIN))?;
    let Some(loudness) = as_mixed.loudness() else { return Ok(None) };
    let up = (target - loudness).min(MOST_UP_DB);
    if as_mixed.peak() * from_db(up) <= from_db(CEILING_DB) {
        return Ok(Some(from_db(up)));
    }
    // Keeping the peaks down makes the whole a little quieter.
    let mut made_up = 0.0;
    for time in 1..=AGAIN {
        let part = |n: u32| f64::from(n) / f64::from(1 + AGAIN);
        let limited = listen(Some(from_db(up + made_up)), part(time), part(time + 1))?;
        let short = loudness + up - limited.loudness().unwrap_or(loudness + up);
        if short.abs() < NEAR_LU {
            break;
        }
        made_up = (made_up + short).clamp(0.0, MOST_MADE_UP_DB);
    }
    Ok(Some(from_db(up + made_up)))
}

/// The picture's size: the project's, or scaled to `short_side`. 4:2:0 needs
/// even dimensions.
fn size(project: &Project, short_side: Option<u32>) -> (u32, u32) {
    let (w, h) = (project.settings.width, project.settings.height);
    let scale = short_side.map_or(1.0, |s| f64::from(s) / f64::from(w.min(h)));
    let even = |v: u32| {
        if scale == 1.0 { (v & !1).max(2) } else { ((f64::from(v) * scale / 2.0).round() as u32 * 2).max(2) }
    };
    (even(w), even(h))
}

/// The picture on its way into the file.
struct PictureOut {
    encoder: encoder::Video,
    name: String,
    stream: usize,
    time_base: Rational,
    /// What the next picture is drawn into.
    frame: frame::Video,
    /// For encoders that take another pixel format.
    convert: Option<(scaling::Context, frame::Video)>,
    packet: Packet,
}

impl PictureOut {
    fn new(octx: &mut format::context::Output, options: &Options, width: u32, height: u32, rate: Rate) -> Result<Self, ExportError> {
        let (codec, name) = options.format.picture_encoder().ok_or(ExportError::NoEncoder(options.format.codec_name()))?;
        let global_header = octx.format().flags().contains(format::Flags::GLOBAL_HEADER);
        let stream = octx.add_stream(codec)?.index();
        let time_base = Rational(rate.den as i32, rate.num as i32);
        let pixel = if options.format == Format::ProRes { Pixel::YUV422P10LE } else { Pixel::YUV420P };
        let mut encoder = codec::context::Context::new_with_codec(codec).encoder().video()?;
        encoder.set_width(width);
        encoder.set_height(height);
        encoder.set_format(pixel);
        encoder.set_time_base(time_base);
        encoder.set_frame_rate(Some(Rational(rate.num as i32, rate.den as i32)));
        encoder.set_colorspace(ffmpeg::color::Space::BT709);
        encoder.set_color_range(ffmpeg::color::Range::MPEG);
        if global_header {
            encoder.set_flags(codec::Flags::GLOBAL_HEADER);
        }
        let mut settings = Dictionary::new();
        let quality = options.quality;
        match name.as_str() {
            "libx264" => {
                settings.set("crf", quality.pick("18", "22", "27"));
                settings.set("preset", "medium");
            }
            "libx265" => {
                settings.set("crf", quality.pick("20", "24", "29"));
                settings.set("preset", "medium");
                settings.set("x265-params", "log-level=error");
            }
            // 422 HQ, 422 and 422 LT.
            "prores_ks" => settings.set("profile", quality.pick("3", "2", "1")),
            _ => {
                // Hardware encoders take a bit rate, in bits per pixel. HEVC
                // needs fewer for the same picture.
                let bits = quality.pick(0.15, 0.09, 0.04) * if options.format == Format::Hevc { 0.65 } else { 1.0 };
                encoder.set_bit_rate((f64::from(width) * f64::from(height) * rate.fps() * bits) as usize);
            }
        }
        let encoder = encoder.open_with(settings)?;
        let mut out = octx.stream_mut(stream).ok_or(ffmpeg::Error::StreamNotFound)?;
        out.set_parameters(&encoder);
        if options.format == Format::Hevc {
            // Apple's players only open HEVC under this name.
            // SAFETY: the stream and its parameters belong to `octx`, which
            // is borrowed for the call.
            unsafe { (*(*out.as_mut_ptr()).codecpar).codec_tag = u32::from_le_bytes(*b"hvc1") };
        }
        let tagged = |pixel| {
            let mut f = frame::Video::new(pixel, width, height);
            f.set_color_space(ffmpeg::color::Space::BT709);
            f.set_color_range(ffmpeg::color::Range::MPEG);
            f
        };
        let convert = match pixel {
            Pixel::YUV420P => None,
            _ => Some((scaling::Context::get(Pixel::YUV420P, width, height, pixel, width, height, scaling::Flags::BICUBIC)?, tagged(pixel))),
        };
        Ok(Self { encoder, name, stream, time_base, frame: tagged(Pixel::YUV420P), convert, packet: Packet::empty() })
    }

    /// Encodes `frame` as frame `index` of the file.
    fn send(&mut self, index: i64, octx: &mut format::context::Output) -> Result<(), ffmpeg::Error> {
        let frame = match &mut self.convert {
            Some((scaler, converted)) => {
                scaler.run(&self.frame, converted)?;
                converted
            }
            None => &mut self.frame,
        };
        frame.set_pts(Some(index));
        self.encoder.send_frame(frame)?;
        self.drain(octx)
    }

    fn finish(&mut self, octx: &mut format::context::Output) -> Result<(), ffmpeg::Error> {
        self.encoder.send_eof()?;
        self.drain(octx)
    }

    fn drain(&mut self, octx: &mut format::context::Output) -> Result<(), ffmpeg::Error> {
        let to = octx.stream(self.stream).ok_or(ffmpeg::Error::StreamNotFound)?.time_base();
        while self.encoder.receive_packet(&mut self.packet).is_ok() {
            // Encoders leave the duration unset when the frame doesn't carry
            // one; without it the MP4 edit list ends a frame early and
            // players drop the last frame.
            if self.packet.duration() <= 0 {
                self.packet.set_duration(1);
            }
            self.packet.set_stream(self.stream);
            self.packet.rescale_ts(self.time_base, to);
            self.packet.write_interleaved(octx)?;
        }
        Ok(())
    }
}

/// The sound on its way into the file.
struct SoundOut {
    encoder: encoder::Audio,
    name: String,
    stream: usize,
    mix: Mix,
    /// Mixed but not encoded yet, interleaved.
    pending: Vec<f32>,
    ended: bool,
    /// Samples written, of how many there will be.
    written: i64,
    total: i64,
    /// Samples the encoder takes at a time.
    chunk: usize,
    packet: Packet,
}

impl SoundOut {
    fn new(octx: &mut format::context::Output, project: Arc<Project>, format: Format, span: &Span, gain: Option<f64>) -> Result<Self, ExportError> {
        let (codec, name) = format.sound_encoder().ok_or(ExportError::NoEncoder(format.sound_codec_name()))?;
        let global_header = octx.format().flags().contains(format::Flags::GLOBAL_HEADER);
        let stream = octx.add_stream(codec)?.index();
        let mut encoder = codec::context::Context::new_with_codec(codec).encoder().audio()?;
        encoder.set_rate(SAMPLE_RATE as i32);
        encoder.set_channel_layout(ChannelLayout::STEREO);
        if format.uncompressed_sound() {
            encoder.set_format(Sample::I32(sample::Type::Packed));
        } else {
            encoder.set_format(Sample::F32(sample::Type::Planar));
            encoder.set_bit_rate(if format == Format::Mp3 { MP3_BIT_RATE } else { AUDIO_BIT_RATE });
        }
        encoder.set_time_base(Rational(1, SAMPLE_RATE as i32));
        if global_header {
            encoder.set_flags(codec::Flags::GLOBAL_HEADER);
        }
        let encoder = encoder.open_with(Dictionary::new())?;
        octx.stream_mut(stream).ok_or(ffmpeg::Error::StreamNotFound)?.set_parameters(&encoder);
        // Uncompressed sound comes in any size.
        let chunk = match encoder.frame_size() as usize {
            0 => 1024,
            n => n,
        };
        let mix = Mix::new(project, span, gain)?;
        let total = span.samples();
        Ok(Self { encoder, name, stream, mix, pending: Vec::new(), ended: false, written: 0, total, chunk, packet: Packet::empty() })
    }

    /// Encodes up to `until` (samples): whole encoder frames, and with `last`
    /// whatever remains, silence-padded if the mix ran out early.
    fn encode(&mut self, until: i64, last: bool, octx: &mut format::context::Output) -> Result<(), ExportError> {
        let until = until.min(self.total);
        let ch = usize::from(CHANNELS);
        while self.written < until {
            let want = (self.chunk as i64).min(self.total - self.written) as usize;
            if !last && (self.written + want as i64 > until || want < self.chunk) {
                break;
            }
            while self.pending.len() < want * ch && !self.ended {
                self.ended = !self.mix.read(&mut self.pending)?;
            }
            if self.pending.len() < want * ch {
                self.pending.resize(want * ch, 0.0);
            }
            let mut f = frame::Audio::new(self.encoder.format(), want, ChannelLayout::STEREO);
            f.set_rate(SAMPLE_RATE);
            if f.is_planar() {
                for c in 0..ch {
                    for (i, s) in f.plane_mut::<f32>(c).iter_mut().take(want).enumerate() {
                        *s = self.pending[i * ch + c];
                    }
                }
            } else {
                for (bytes, s) in f.data_mut(0).as_chunks_mut::<4>().0.iter_mut().zip(&self.pending[..want * ch]) {
                    // The top 24 bits are what is written.
                    let v = (f64::from(s.clamp(-1.0, 1.0)) * f64::from((1 << 23) - 1)).round() as i32;
                    *bytes = (v << 8).to_ne_bytes();
                }
            }
            self.pending.drain(..want * ch);
            f.set_pts(Some(self.written));
            self.written += want as i64;
            self.encoder.send_frame(&f)?;
            self.drain(octx)?;
        }
        Ok(())
    }

    fn finish(&mut self, octx: &mut format::context::Output) -> Result<(), ffmpeg::Error> {
        self.encoder.send_eof()?;
        self.drain(octx)
    }

    fn drain(&mut self, octx: &mut format::context::Output) -> Result<(), ffmpeg::Error> {
        let to = octx.stream(self.stream).ok_or(ffmpeg::Error::StreamNotFound)?.time_base();
        while self.encoder.receive_packet(&mut self.packet).is_ok() {
            self.packet.set_stream(self.stream);
            self.packet.rescale_ts(Rational(1, SAMPLE_RATE as i32), to);
            self.packet.write_interleaved(octx)?;
        }
        Ok(())
    }
}

/// Whether some frame of `project` may take blending, moving or resizing
/// clips, as far as can be told without decoding them.
fn needs_compositing(project: &Project) -> bool {
    let tracks = || project.tracks.iter().filter(|t| t.kind == TrackKind::Video && !t.hidden);
    let placed = tracks().flat_map(|t| &t.clips).any(|c| c.placement != Placement::default() || !c.grade.is_neutral() || !c.keys.is_empty() || !c.zooms.is_empty() || c.mount.is_some());
    let pointed = tracks().flat_map(|t| &t.clips).any(|c| c.cursor.shown && project.media.get(&c.media).is_some_and(|m| pointer::left_out(&m.path)));
    let stills = tracks().flat_map(|t| &t.clips).any(|c| project.is_still(c));
    let passing = tracks().flat_map(|t| &t.clips).any(|c| c.enter.is_some() || c.exit.is_some());
    let mut spans: Vec<_> = tracks().flat_map(|t| &t.clips).map(|c| (c.start, c.end())).collect();
    spans.sort();
    placed || pointed || stills || passing || spans.windows(2).any(|w| w[1].0 < w[0].1)
}

/// Draws the timeline's pictures into the encoder's frames. One way for the
/// whole file where that can be told ahead, so nothing about the picture
/// shifts part way through.
struct Painter {
    compositor: Option<Compositor>,
    scaler: Scaler,
    from_rgb: Option<scaling::Context>,
    drawn: Option<frame::Video>,
}

impl Painter {
    fn new(project: &Project, width: u32, height: u32) -> Self {
        // Without a GPU, it may still turn out that nothing needs one.
        let compositor = needs_compositing(project).then(|| Compositor::new(width, height).ok()).flatten();
        Self { compositor, scaler: Scaler::default(), from_rgb: None, drawn: None }
    }

    fn paint(&mut self, picture: Arc<Picture>, out: &mut frame::Video) -> Result<(), ExportError> {
        let (width, height) = (out.width(), out.height());
        if self.compositor.is_none() {
            if picture.layers.is_empty() {
                return Ok(self.scaler.render(&VideoFrame::black(picture.aspect), out)?);
            }
            if let Some(frame) = picture.plain() {
                return Ok(self.scaler.render(frame, out)?);
            }
            // A video turned out to have see-through parts.
            self.compositor = Some(Compositor::new(width, height).map_err(ExportError::Draw)?);
        }
        let image = self.compositor.as_mut().expect("made above").draw(picture).map_err(ExportError::Draw)?;
        let drawn = self.drawn.get_or_insert_with(|| frame::Video::new(Pixel::BGRA, width, height));
        image.copy_into(drawn);
        if self.from_rgb.is_none() {
            self.from_rgb = Some(rgb_scaler((width, height), Pixel::YUV420P, (width, height), true, false)?);
        }
        Ok(self.from_rgb.as_mut().expect("set above").run(drawn, out)?)
    }
}

/// A scaler from drawn pictures to YUV, with the colours of BT.709 or else
/// BT.601, in full or limited range.
pub(crate) fn rgb_scaler(from: (u32, u32), to: Pixel, size: (u32, u32), bt709: bool, full_range: bool) -> Result<scaling::Context, ffmpeg::Error> {
    let mut scaler = scaling::Context::get(Pixel::BGRA, from.0, from.1, to, size.0, size.1, scaling::Flags::BICUBIC)?;
    // SAFETY: the context is valid for the call, and the coefficient tables
    // are FFmpeg's own statics.
    unsafe {
        use ffmpeg::ffi::{SWS_CS_ITU601, SWS_CS_ITU709, sws_getCoefficients, sws_setColorspaceDetails};
        let matrix = sws_getCoefficients(if bt709 { SWS_CS_ITU709 } else { SWS_CS_ITU601 });
        sws_setColorspaceDetails(scaler.as_mut_ptr(), matrix, 1, matrix, i32::from(full_range), 0, 1 << 16, 1 << 16);
    }
    Ok(scaler)
}

/// Scales each timeline frame into the output frame, keeping its displayed
/// aspect and filling the rest with black.
#[derive(Default)]
struct Scaler {
    context: Option<(Pixel, u32, u32, u32, u32, scaling::Context)>,
    source: Option<frame::Video>,
    scaled: Option<frame::Video>,
}

impl Scaler {
    fn render(&mut self, src: &VideoFrame, out: &mut frame::Video) -> Result<(), ffmpeg::Error> {
        let (ow, oh) = (out.width(), out.height());
        let (sw, sh) = (src.planes[0].width, src.planes[0].height);
        // Fit inside the output, on even sizes and offsets for 4:2:0.
        let out_aspect = f64::from(ow) / f64::from(oh);
        let aspect = if src.display_aspect > 0.0 { src.display_aspect } else { f64::from(sw) / f64::from(sh) };
        let (fw, fh) = if aspect > out_aspect {
            (ow, ((f64::from(ow) / aspect).round() as u32 & !1).clamp(2, oh))
        } else {
            (((f64::from(oh) * aspect).round() as u32 & !1).clamp(2, ow), oh)
        };
        let (x, y) = (((ow - fw) / 2) & !1, ((oh - fh) / 2) & !1);

        // Full-range sources are tagged as such so the scaler maps them to
        // the limited range the output uses.
        let format = if src.full_range { Pixel::YUVJ420P } else { Pixel::YUV420P };
        if !matches!(&self.source, Some(f) if f.format() == format && f.width() == sw && f.height() == sh) {
            self.source = Some(frame::Video::new(format, sw, sh));
        }
        let source = self.source.as_mut().expect("set above");
        for (i, plane) in src.planes.iter().enumerate() {
            let stride = source.stride(i);
            let dst = source.data_mut(i);
            for row in 0..plane.height as usize {
                let from = row * plane.stride as usize;
                let len = plane.width as usize;
                dst[row * stride..row * stride + len].copy_from_slice(&plane.data[from..from + len]);
            }
        }

        // The output is BT.709; swscale won't convert between YUV matrices.
        if src.matrix == 1 {
            bt601_to_bt709(source, src.full_range);
        }

        let stale = !matches!(&self.context, Some((f, a, b, c, d, _)) if *f == format && *a == sw && *b == sh && *c == fw && *d == fh);
        if stale {
            let ctx = scaling::Context::get(format, sw, sh, Pixel::YUV420P, fw, fh, scaling::Flags::BICUBIC)?;
            self.context = Some((format, sw, sh, fw, fh, ctx));
        }
        let (.., ctx) = self.context.as_mut().expect("set above");

        if (fw, fh) == (ow, oh) {
            return ctx.run(source, out);
        }
        if !matches!(&self.scaled, Some(f) if f.width() == fw && f.height() == fh) {
            self.scaled = Some(frame::Video::new(Pixel::YUV420P, fw, fh));
        }
        let scaled = self.scaled.as_mut().expect("set above");
        ctx.run(source, scaled)?;
        for (i, (black, shift)) in [(16u8, 0u32), (128, 1), (128, 1)].into_iter().enumerate() {
            let stride = out.stride(i);
            let (pw, ph) = (ow >> shift, oh >> shift);
            let (px, py, sw, sh) = (x >> shift, y >> shift, fw >> shift, fh >> shift);
            let src_stride = scaled.stride(i);
            let src_data = scaled.data(i);
            let dst = out.data_mut(i);
            for row in 0..ph as usize {
                let line = &mut dst[row * stride..row * stride + pw as usize];
                line.fill(black);
                let r = row as u32;
                if r >= py && r < py + sh {
                    let s = (r - py) as usize * src_stride;
                    line[px as usize..(px + sw) as usize].copy_from_slice(&src_data[s..s + sw as usize]);
                }
            }
        }
        Ok(())
    }
}

/// Converts a 4:2:0 picture's colours from the BT.601 matrix to BT.709 in
/// place, so they look the same once the file is tagged BT.709.
fn bt601_to_bt709(picture: &mut frame::Video, full_range: bool) {
    // YCbCr to YCbCr (Y in 0..1, chroma in -0.5..0.5), from the two
    // standards' RGB matrices.
    const Y_CB: f32 = -0.115_549_75;
    const Y_CR: f32 = -0.207_937_64;
    const CB_CB: f32 = 1.018_639_7;
    const CB_CR: f32 = 0.114_617_95;
    const CR_CB: f32 = 0.075_049_45;
    const CR_CR: f32 = 1.025_327_1;
    // Chroma codes span 224 steps and luma 219 in limited range; both 255
    // in full range.
    let luma_per_chroma = if full_range { 1.0 } else { 219.0 / 224.0 };
    let (w, h) = (picture.width() as usize, picture.height() as usize);
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    let (ys, cbs, crs) = (picture.stride(0), picture.stride(1), picture.stride(2));
    let cb: Vec<u8> = picture.data(1).to_vec();
    let cr: Vec<u8> = picture.data(2).to_vec();
    let clamp = |v: f32| v.round().clamp(0.0, 255.0) as u8;

    let luma = picture.data_mut(0);
    for row in 0..h {
        for col in 0..w {
            let c = (row / 2) * cbs + col / 2;
            let (b, r) = (f32::from(cb[c]) - 128.0, f32::from(cr[(row / 2) * crs + col / 2]) - 128.0);
            let y = &mut luma[row * ys + col];
            *y = clamp(f32::from(*y) + luma_per_chroma * (Y_CB * b + Y_CR * r));
        }
    }
    for row in 0..ch {
        for col in 0..cw {
            let (b, r) = (f32::from(cb[row * cbs + col]) - 128.0, f32::from(cr[row * crs + col]) - 128.0);
            picture.data_mut(1)[row * cbs + col] = clamp(128.0 + CB_CB * b + CB_CR * r);
            picture.data_mut(2)[row * crs + col] = clamp(128.0 + CR_CB * b + CR_CR * r);
        }
    }
}
