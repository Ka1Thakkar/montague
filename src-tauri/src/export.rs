//! Renders the timeline to an MP4 file: the same picture the preview shows,
//! at the project's size, and the same sound mix, encoded as H.264 and AAC.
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

use crate::preview::audio::AudioSource;
use crate::preview::timeline_audio::TimelineAudio;
use crate::preview::timeline_video::TimelineVideo;
use crate::preview::renderer::Compositor;
use crate::preview::{Picture, VideoFrame, decode};
use crate::project::time::FLICKS_PER_SECOND;
use crate::project::{Placement, Project, TrackKind};

const SAMPLE_RATE: u32 = 48_000;
const CHANNELS: u16 = 2;
const AUDIO_BIT_RATE: usize = 192_000;

#[derive(Debug)]
pub enum ExportError {
    /// The timeline has nothing on it.
    Empty,
    /// No H.264 or AAC encoder in this FFmpeg build.
    NoEncoder(&'static str),
    /// The output is one of the project's own media files.
    WouldOverwriteSource(PathBuf),
    Cancelled,
    /// The layers couldn't be drawn.
    Draw(String),
    Ffmpeg(ffmpeg::Error),
    Io(std::io::Error),
}

impl fmt::Display for ExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExportError::Empty => f.write_str("the timeline is empty"),
            ExportError::NoEncoder(what) => write!(f, "FFmpeg has no {what} encoder"),
            ExportError::WouldOverwriteSource(p) => {
                write!(f, "{} is used in the project, so the export can't replace it", p.display())
            }
            ExportError::Cancelled => f.write_str("export cancelled"),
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

/// What was written.
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Exported {
    pub path: PathBuf,
    pub frames: u64,
    pub width: u32,
    pub height: u32,
    /// The H.264 encoder used, e.g. `libx264`.
    pub encoder: String,
}

/// Renders `project` to `out` as MP4. `progress` gets the fraction done
/// (0 to 1) after every frame and returns false to cancel.
pub fn export(project: Arc<Project>, out: &Path, progress: &mut dyn FnMut(f64) -> bool) -> Result<Exported, ExportError> {
    decode::init()?;
    let duration = project.duration();
    if duration.0 <= 0 {
        return Err(ExportError::Empty);
    }
    let same = |a: &Path, b: &Path| match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    };
    if let Some(m) = project.media.values().find(|m| same(&m.path, out)) {
        return Err(ExportError::WouldOverwriteSource(m.path.clone()));
    }
    let partial = partial_path(out);
    let result = write(project, &partial, progress);
    match result {
        Ok(mut exported) => {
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

fn write(project: Arc<Project>, path: &Path, progress: &mut dyn FnMut(f64) -> bool) -> Result<Exported, ExportError> {
    let settings = project.settings.clone();
    // 4:2:0 needs even dimensions.
    let width = (settings.width & !1).max(2);
    let height = (settings.height & !1).max(2);
    let rate = settings.rate;
    let frame_tb = Rational(rate.den as i32, rate.num as i32);
    let duration = project.duration();
    let frames = (duration.0 + rate.frame().0 - 1).div_euclid(rate.frame().0) as u64;
    let total_samples = (i128::from(duration.0) * i128::from(SAMPLE_RATE) / i128::from(FLICKS_PER_SECOND)) as i64;

    let mut octx = format::output_as(path, "mp4")?;
    let global_header = octx.format().flags().contains(format::Flags::GLOBAL_HEADER);

    // Picture.
    let (video_codec, encoder_name) = ["libx264", "h264_videotoolbox"]
        .into_iter()
        .find_map(|name| encoder::find_by_name(name).map(|c| (c, name.to_string())))
        .or_else(|| encoder::find(codec::Id::H264).map(|c| (c, c.name().to_string())))
        .ok_or(ExportError::NoEncoder("H.264"))?;
    let video_index = octx.add_stream(video_codec)?.index();
    let mut video = codec::context::Context::new_with_codec(video_codec).encoder().video()?;
    video.set_width(width);
    video.set_height(height);
    video.set_format(Pixel::YUV420P);
    video.set_time_base(frame_tb);
    video.set_frame_rate(Some(Rational(rate.num as i32, rate.den as i32)));
    video.set_colorspace(ffmpeg::color::Space::BT709);
    video.set_color_range(ffmpeg::color::Range::MPEG);
    if global_header {
        video.set_flags(codec::Flags::GLOBAL_HEADER);
    }
    let mut options = Dictionary::new();
    if encoder_name == "libx264" {
        options.set("crf", "18");
        options.set("preset", "medium");
    } else {
        // Hardware encoders take a bit rate: about 0.15 bits per pixel.
        video.set_bit_rate((f64::from(width * height) * rate.fps() * 0.15) as usize);
    }
    let mut video = video.open_with(options)?;
    octx.stream_mut(video_index).ok_or(ffmpeg::Error::StreamNotFound)?.set_parameters(&video);

    // Sound.
    let audio_codec = encoder::find(codec::Id::AAC).ok_or(ExportError::NoEncoder("AAC"))?;
    let audio_index = octx.add_stream(audio_codec)?.index();
    let mut audio = codec::context::Context::new_with_codec(audio_codec).encoder().audio()?;
    audio.set_rate(SAMPLE_RATE as i32);
    audio.set_channel_layout(ChannelLayout::STEREO);
    audio.set_format(Sample::F32(sample::Type::Planar));
    audio.set_bit_rate(AUDIO_BIT_RATE);
    audio.set_time_base(Rational(1, SAMPLE_RATE as i32));
    if global_header {
        audio.set_flags(codec::Flags::GLOBAL_HEADER);
    }
    let mut audio = audio.open_with(Dictionary::new())?;
    octx.stream_mut(audio_index).ok_or(ffmpeg::Error::StreamNotFound)?.set_parameters(&audio);
    let audio_frame_size = (audio.frame_size() as usize).max(1);

    let mut header = Dictionary::new();
    header.set("movflags", "+faststart");
    octx.write_header_with(header)?;
    let video_stream_tb = octx.stream(video_index).ok_or(ffmpeg::Error::StreamNotFound)?.time_base();
    let audio_stream_tb = octx.stream(audio_index).ok_or(ffmpeg::Error::StreamNotFound)?.time_base();

    let mut painter = Painter::new(&project, width, height);
    let mut pictures = TimelineVideo::new(project.clone());
    let mut sound = TimelineAudio::new(project, SAMPLE_RATE, CHANNELS);
    sound.seek(0.0)?;
    let mut pending: Vec<f32> = Vec::new();
    let mut samples_written: i64 = 0;
    let mut sound_ended = false;
    let mut packet = Packet::empty();

    let mut drain_video = |video: &mut encoder::Video, octx: &mut format::context::Output| -> Result<(), ffmpeg::Error> {
        while video.receive_packet(&mut packet).is_ok() {
            // Encoders leave the duration unset when the frame doesn't carry
            // one; without it the MP4 edit list ends a frame early and
            // players drop the last frame.
            if packet.duration() <= 0 {
                packet.set_duration(1);
            }
            packet.set_stream(video_index);
            packet.rescale_ts(frame_tb, video_stream_tb);
            packet.write_interleaved(octx)?;
        }
        Ok(())
    };
    let mut audio_packet = Packet::empty();
    let mut drain_audio = |audio: &mut encoder::Audio, octx: &mut format::context::Output| -> Result<(), ffmpeg::Error> {
        while audio.receive_packet(&mut audio_packet).is_ok() {
            audio_packet.set_stream(audio_index);
            audio_packet.rescale_ts(Rational(1, SAMPLE_RATE as i32), audio_stream_tb);
            audio_packet.write_interleaved(octx)?;
        }
        Ok(())
    };

    // Sound up to `until` (samples): whole encoder frames, and with `last`
    // whatever remains, silence-padded if the mix ran out early.
    let mut encode_sound = |until: i64,
                            last: bool,
                            audio: &mut encoder::Audio,
                            octx: &mut format::context::Output|
     -> Result<(), ExportError> {
        let until = until.min(total_samples);
        let ch = usize::from(CHANNELS);
        while samples_written < until {
            let want = (audio_frame_size as i64).min(total_samples - samples_written) as usize;
            if !last && (samples_written + want as i64 > until || want < audio_frame_size) {
                break;
            }
            while pending.len() < want * ch && !sound_ended {
                sound_ended = !sound.read(&mut pending)?;
            }
            if pending.len() < want * ch {
                pending.resize(want * ch, 0.0);
            }
            let mut f = frame::Audio::new(Sample::F32(sample::Type::Planar), want, ChannelLayout::STEREO);
            f.set_rate(SAMPLE_RATE);
            for c in 0..ch {
                let plane = f.plane_mut::<f32>(c);
                for (i, s) in plane.iter_mut().take(want).enumerate() {
                    *s = pending[i * ch + c];
                }
            }
            pending.drain(..want * ch);
            f.set_pts(Some(samples_written));
            samples_written += want as i64;
            audio.send_frame(&f)?;
            drain_audio(audio, octx)?;
        }
        Ok(())
    };

    let mut out = frame::Video::new(Pixel::YUV420P, width, height);
    out.set_color_space(ffmpeg::color::Space::BT709);
    out.set_color_range(ffmpeg::color::Range::MPEG);
    let mut index: u64 = 0;
    let mut shown = pictures.seek(0.0, &|| false)?;
    while let Some(s) = shown {
        if index >= frames {
            break;
        }
        painter.paint(s.picture, &mut out)?;
        out.set_pts(Some(index as i64));
        video.send_frame(&out)?;
        drain_video(&mut video, &mut octx)?;
        index += 1;
        // Keep the sound level with the picture so the muxer can interleave
        // without buffering the whole file.
        let until = (i128::from(index as i64) * i128::from(rate.den) * i128::from(SAMPLE_RATE) / i128::from(rate.num)) as i64;
        encode_sound(until, false, &mut audio, &mut octx)?;
        if !progress(index as f64 / frames as f64) {
            return Err(ExportError::Cancelled);
        }
        shown = pictures.next(None)?;
    }
    encode_sound(total_samples, true, &mut audio, &mut octx)?;

    video.send_eof()?;
    drain_video(&mut video, &mut octx)?;
    audio.send_eof()?;
    drain_audio(&mut audio, &mut octx)?;
    octx.write_trailer()?;
    Ok(Exported { path: path.to_path_buf(), frames: index, width, height, encoder: encoder_name })
}

/// Whether some frame of `project` may take blending, moving or resizing
/// clips, as far as can be told without decoding them.
fn needs_compositing(project: &Project) -> bool {
    let tracks = || project.tracks.iter().filter(|t| t.kind == TrackKind::Video && !t.hidden);
    let placed = tracks().flat_map(|t| &t.clips).any(|c| c.placement != Placement::default());
    let stills = tracks().flat_map(|t| &t.clips).any(|c| project.is_still(c));
    let passing = tracks().flat_map(|t| &t.clips).any(|c| c.enter.is_some() || c.exit.is_some());
    let mut spans: Vec<_> = tracks().flat_map(|t| &t.clips).map(|c| (c.start, c.end())).collect();
    spans.sort();
    placed || stills || passing || spans.windows(2).any(|w| w[1].0 < w[0].1)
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
