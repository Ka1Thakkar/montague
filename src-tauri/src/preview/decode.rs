//! FFmpeg demux and decode for one video stream, with frame-accurate seeking.
//! Independent of Tauri, so the headless `preview-bench` binary can use it.
//!
//! Times in this module's API are on a zero-based media timeline: the first
//! frame of the stream is at 0 even when the container starts at a non-zero
//! timestamp.

use std::path::Path;

use ffmpeg_next as ffmpeg;
use ffmpeg::format::Pixel;
use ffmpeg::software::scaling;

use super::{Plane, VideoFrame};

pub use ffmpeg::Error;

/// Initialises FFmpeg. Safe to call more than once.
pub fn init() -> Result<(), Error> {
    ffmpeg::init()?;
    // Encoders and muxers report statistics at the default level; keep
    // FFmpeg's own output to problems.
    ffmpeg::log::set_level(ffmpeg::log::Level::Error);
    Ok(())
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaInfo {
    pub path: String,
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    /// Width over height as displayed.
    pub aspect: f64,
    pub fps: f64,
    pub codec: String,
    pub pixel_format: String,
    /// Codec of the file's audio track, if it has one.
    pub audio_codec: Option<String>,
}

/// A decoded frame and its time on the media timeline.
pub struct Decoded {
    pub frame: ffmpeg::frame::Video,
    pub time: f64,
    /// Decoded straight after the previous frame, with no demux seek between:
    /// that frame ends where this one starts.
    pub continues: bool,
}

impl Decoded {
    /// Another reference to the same frame data, without copying pixels.
    pub fn share(&self) -> Result<Decoded, Error> {
        let mut frame = ffmpeg::frame::Video::empty();
        // SAFETY: both frames are valid; av_frame_ref only adds a reference
        // to the source's refcounted buffers.
        match unsafe { ffmpeg::ffi::av_frame_ref(frame.as_mut_ptr(), self.frame.as_ptr()) } {
            0 => Ok(Decoded { frame, time: self.time, continues: self.continues }),
            e => Err(Error::from(e)),
        }
    }

    /// Bytes of pixel data this frame keeps alive.
    pub fn size(&self) -> usize {
        (0..self.frame.planes()).map(|i| self.frame.data(i).len()).sum()
    }
}

/// What a seek produced.
pub enum SeekResult {
    /// The frame on screen at the target time.
    Exact(Decoded),
    /// Cancelled part way: the closest frame decoded so far, worth showing as
    /// feedback while the user is still scrubbing.
    Approximate(Decoded),
    /// Nothing to show (empty stream, or cancelled before any frame).
    Nothing,
}

/// Seeks shorter than this, forward from the current frame, decode through
/// instead of jumping back to a keyframe.
const DECODE_THROUGH_SECS: f64 = 2.0;

pub struct Media {
    input: ffmpeg::format::context::Input,
    decoder: ffmpeg::decoder::Video,
    stream_index: usize,
    time_base: f64,
    /// Stream timestamp (seconds) of the timeline origin.
    origin: f64,
    frame_duration: f64,
    pub duration: f64,
    eof_sent: bool,
    /// Timeline time of the most recently decoded frame, if known.
    last_time: Option<f64>,
    /// A frame already decoded but not yet consumed (seek looked one frame
    /// past its target).
    lookahead: Option<Decoded>,
    /// Set after a demux seek until a frame with a real timestamp arrives:
    /// frames without one are then placed at the seek target.
    seek_anchor: Option<f64>,
}

impl Media {
    /// Whether it is a still image rather than a video.
    pub fn is_still(&self) -> bool {
        is_still(&self.input)
    }

    pub fn open(path: &Path) -> Result<(Self, MediaInfo), Error> {
        let input = ffmpeg::format::input(path)?;
        let stream = input
            .streams()
            .best(ffmpeg::media::Type::Video)
            .ok_or(Error::StreamNotFound)?;
        let stream_index = stream.index();
        let tb = stream.time_base();
        let time_base = tb.numerator() as f64 / tb.denominator() as f64;
        let rate = stream.avg_frame_rate();
        let fps = if rate.denominator() != 0 && rate.numerator() != 0 {
            rate.numerator() as f64 / rate.denominator() as f64
        } else {
            30.0
        };
        let origin = match stream.start_time() {
            ffmpeg::ffi::AV_NOPTS_VALUE => 0.0,
            start => start as f64 * time_base,
        };

        let mut context = ffmpeg::codec::context::Context::from_parameters(stream.parameters())?;
        context.set_threading(ffmpeg::codec::threading::Config {
            kind: ffmpeg::codec::threading::Type::Frame,
            count: 0,
        });
        let decoder = context.decoder().video()?;

        let duration = if stream.duration() > 0 {
            stream.duration() as f64 * time_base
        } else if input.duration() > 0 {
            input.duration() as f64 / f64::from(ffmpeg::ffi::AV_TIME_BASE)
        } else {
            0.0
        };
        let info = MediaInfo {
            path: path.display().to_string(),
            duration,
            width: decoder.width(),
            height: decoder.height(),
            aspect: display_aspect(decoder.width(), decoder.height(), decoder.aspect_ratio()),
            fps,
            codec: decoder.codec().map(|c| c.name().to_string()).unwrap_or_default(),
            pixel_format: format!("{:?}", decoder.format()),
            audio_codec: input
                .streams()
                .best(ffmpeg::media::Type::Audio)
                .map(|s| s.parameters().id().name().to_string()),
        };
        Ok((
            Self {
                input,
                decoder,
                stream_index,
                time_base,
                origin,
                frame_duration: 1.0 / fps,
                duration,
                eof_sent: false,
                last_time: None,
                lookahead: None,
                seek_anchor: None,
            },
            info,
        ))
    }

    /// Stream timestamp (seconds) of the timeline origin. Other streams in the
    /// file (audio) use it to share the same zero.
    pub fn origin(&self) -> f64 {
        self.origin
    }

    /// Nominal duration of one frame, in seconds.
    pub fn frame_duration(&self) -> f64 {
        self.frame_duration
    }

    /// Decodes the next frame, or `None` at end of stream.
    pub fn next_frame(&mut self) -> Result<Option<Decoded>, Error> {
        if let Some(d) = self.lookahead.take() {
            return Ok(Some(d));
        }
        let mut frame = ffmpeg::frame::Video::empty();
        loop {
            match self.decoder.receive_frame(&mut frame) {
                Ok(()) => {
                    let time = match frame.timestamp() {
                        Some(ts) => {
                            self.seek_anchor = None;
                            ts as f64 * self.time_base - self.origin
                        }
                        // No timestamp: continue from the previous frame, or
                        // from the seek target right after a demux seek.
                        None => match (self.last_time, self.seek_anchor.take()) {
                            (_, Some(anchor)) => anchor,
                            (Some(last), None) => last + self.frame_duration,
                            (None, None) => 0.0,
                        },
                    };
                    let continues = self.last_time.is_some();
                    self.last_time = Some(time);
                    return Ok(Some(Decoded { frame, time, continues }));
                }
                Err(Error::Eof) => return Ok(None),
                Err(Error::Other { errno }) if errno == ffmpeg::util::error::EAGAIN => {}
                Err(e) => return Err(e),
            }
            if self.eof_sent {
                return Ok(None);
            }
            // Feed packets until the decoder has something for us.
            let mut packet = ffmpeg::Packet::empty();
            match packet.read(&mut self.input) {
                Ok(()) => {
                    if packet.stream() == self.stream_index {
                        self.decoder.send_packet(&packet)?;
                    }
                }
                Err(Error::Eof) => {
                    self.decoder.send_eof()?;
                    self.eof_sent = true;
                }
                Err(e) => return Err(e),
            }
        }
    }

    /// Frame-accurate seek to timeline time `t`.
    pub fn seek(&mut self, t: f64) -> Result<SeekResult, Error> {
        self.seek_cancellable(t, &|| false, &mut |_| {}).map(|(r, _)| r)
    }

    /// Frame-accurate seek that checks `cancelled` between decoded frames, so a
    /// newer request can take over. `on_frame` sees every frame decoded on the
    /// way, so the caller can cache them. Also returns how many frames were
    /// decoded.
    pub fn seek_cancellable(
        &mut self,
        t: f64,
        cancelled: &dyn Fn() -> bool,
        on_frame: &mut dyn FnMut(&Decoded),
    ) -> Result<(SeekResult, u32), Error> {
        let t = t.clamp(0.0, (self.duration - self.frame_duration).max(0.0));
        // The frame on screen at `t` is the last one starting at or before
        // `t`. EPSILON absorbs float error in targets built from frame counts.
        let eps = self.frame_duration * 0.01;

        // Decoding forward from where we are is cheaper than a demux seek when
        // `t` is close ahead. With a lookahead, the next frame we'd get is the
        // lookahead itself; without one, the last decoded frame is already
        // consumed, so `t` must be at or past the frame after it.
        let mut decode_through = !self.eof_sent
            && match (&self.lookahead, self.last_time) {
                (Some(l), _) => t + eps >= l.time && t - l.time < DECODE_THROUGH_SECS,
                (None, Some(c)) => t + eps >= c + self.frame_duration && t - c < DECODE_THROUGH_SECS,
                (None, None) => false,
            };

        let mut decoded = 0;
        'seek: loop {
            if !decode_through {
                let ts = ((t + self.origin) * f64::from(ffmpeg::ffi::AV_TIME_BASE)) as i64;
                self.input.seek(ts, ..ts)?;
                self.decoder.flush();
                self.eof_sent = false;
                self.last_time = None;
                self.lookahead = None;
                self.seek_anchor = Some(t);
            }

            let mut previous: Option<Decoded> = None;
            while let Some(d) = self.next_frame()? {
                decoded += 1;
                on_frame(&d);
                if (d.time - t).abs() <= eps {
                    return Ok((SeekResult::Exact(d), decoded));
                }
                if d.time > t {
                    match previous {
                        // `previous` covers `t`. Keep this frame as lookahead
                        // so playback resumes without skipping it.
                        Some(prev) => {
                            self.lookahead = Some(d);
                            return Ok((SeekResult::Exact(prev), decoded));
                        }
                        // Overshot on the first frame while decoding through
                        // (variable frame rate): fall back to a real seek.
                        None if decode_through => {
                            decode_through = false;
                            continue 'seek;
                        }
                        // The demuxer landed past `t` (e.g. `t` is before the
                        // first frame): this is the best frame there is.
                        None => return Ok((SeekResult::Exact(d), decoded)),
                    }
                }
                if cancelled() {
                    return Ok((SeekResult::Approximate(d), decoded));
                }
                previous = Some(d);
            }
            if decode_through && previous.is_none() {
                // Hit the end while decoding through: retry with a real seek.
                decode_through = false;
                continue;
            }
            // End of stream: the last frame covers everything after it.
            return Ok((previous.map_or(SeekResult::Nothing, SeekResult::Exact), decoded));
        }
    }

}

/// Turns decoded frames into the planar YUV 4:2:0 the renderer uploads,
/// converting other pixel formats on the CPU.
#[derive(Default)]
pub struct Converter {
    scaler: Option<(Pixel, u32, u32, scaling::Context)>,
}

/// Width over height as displayed, for a picture whose pixels are `sar` wide
/// for each one high.
fn display_aspect(width: u32, height: u32, sar: ffmpeg::Rational) -> f64 {
    let sar = if sar.numerator() > 0 && sar.denominator() > 0 {
        f64::from(sar.numerator()) / f64::from(sar.denominator())
    } else {
        1.0
    };
    f64::from(width) * sar / f64::from(height.max(1))
}

/// Whether pictures in this format carry how see-through each pixel is.
fn has_alpha(format: Pixel) -> bool {
    use ffmpeg::ffi::{AV_PIX_FMT_FLAG_ALPHA, AV_PIX_FMT_FLAG_PAL};
    // SAFETY: descriptors are FFmpeg's own statics.
    let flags = unsafe { ffmpeg::ffi::av_pix_fmt_desc_get(format.into()).as_ref() }.map_or(0, |d| d.flags);
    flags & (AV_PIX_FMT_FLAG_ALPHA as u64 | AV_PIX_FMT_FLAG_PAL as u64) != 0
}

/// One bit a pixel, which the scaler makes all the way black or white.
fn is_mono(format: Pixel) -> bool {
    matches!(format, Pixel::MonoBlack | Pixel::MonoWhite)
}

/// Whether the scaler takes this format as full range whatever it says, and
/// so turns it into limited range: the "J" formats, and shades of grey.
fn scaled_from_full(format: Pixel) -> bool {
    // SAFETY: as above.
    let grey = unsafe { ffmpeg::ffi::av_pix_fmt_desc_get(format.into()).as_ref() }.is_some_and(|d| d.nb_components <= 2);
    (grey && !is_mono(format)) || matches!(format, Pixel::YUVJ422P | Pixel::YUVJ444P | Pixel::YUVJ440P | Pixel::YUVJ411P)
}

fn is_rgb(format: Pixel) -> bool {
    use ffmpeg::ffi::{AV_PIX_FMT_FLAG_PAL, AV_PIX_FMT_FLAG_RGB};
    // SAFETY: as above.
    let flags = unsafe { ffmpeg::ffi::av_pix_fmt_desc_get(format.into()).as_ref() }.map_or(0, |d| d.flags);
    flags & (AV_PIX_FMT_FLAG_RGB as u64 | AV_PIX_FMT_FLAG_PAL as u64) != 0
}

impl Converter {
    pub fn convert(&mut self, decoded: &Decoded) -> Result<VideoFrame, Error> {
        let frame = &decoded.frame;
        let (w, h) = (frame.width(), frame.height());
        let mut converted = None;
        let src = match frame.format() {
            Pixel::YUV420P | Pixel::YUVJ420P => frame,
            format => {
                let stale = !matches!(&self.scaler, Some((f, sw, sh, _)) if *f == format && *sw == w && *sh == h);
                if stale {
                    let to = if has_alpha(format) { Pixel::YUVA420P } else { Pixel::YUV420P };
                    let ctx = scaling::Context::get(format, w, h, to, w, h, scaling::Flags::BILINEAR)?;
                    self.scaler = Some((format, w, h, ctx));
                }
                let mut out = ffmpeg::frame::Video::empty();
                self.scaler.as_mut().unwrap().3.run(frame, &mut out)?;
                converted.insert(out)
            }
        };
        let plane = |i: usize| Plane {
            data: src.data(i).to_vec(),
            stride: src.stride(i) as u32,
            width: src.plane_width(i),
            height: src.plane_height(i),
        };
        let planes = std::array::from_fn(plane);
        // A picture that says it could be see-through but nowhere is, as
        // screenshots do, is solid.
        let alpha = (src.format() == Pixel::YUVA420P).then(|| plane(3)).filter(|p| {
            p.data.chunks(p.stride.max(1) as usize).take(p.height as usize).any(|row| row[..p.width as usize].iter().any(|&a| a < 255))
        });
        // The scaler turns RGB and these into limited range, and RGB into
        // BT.601; other formats keep the range they had.
        let rgb = is_rgb(frame.format());
        let full_range = match frame.format() {
            f if is_mono(f) || f == Pixel::YUVJ420P => true,
            f if rgb || scaled_from_full(f) => false,
            _ => frame.color_range() == ffmpeg::color::Range::JPEG,
        };
        let matrix = match frame.color_space() {
            _ if rgb => 1,
            ffmpeg::color::Space::BT709 => 0,
            ffmpeg::color::Space::BT470BG | ffmpeg::color::Space::SMPTE170M => 1,
            // Unspecified: guess from size, as players do.
            _ => u32::from(h < 720),
        };
        Ok(VideoFrame {
            planes,
            pts: decoded.time,
            display_aspect: display_aspect(w, h, frame.aspect_ratio()),
            matrix,
            full_range,
            alpha,
        })
    }
}

/// How long a new clip of a still is, seconds.
const STILL_SECS: f64 = 5.0;

/// Whether FFmpeg opened a picture file rather than a video.
fn is_still(input: &ffmpeg::format::context::Input) -> bool {
    let format = input.format();
    let name = format.name();
    name == "image2" || name.ends_with("_pipe")
}

/// The picture in a still image file.
pub fn still(path: &Path) -> Result<VideoFrame, Error> {
    let (mut media, _) = Media::open(path)?;
    let decoded = media.next_frame()?.ok_or(Error::StreamNotFound)?;
    let mut frame = Converter::default().convert(&decoded)?;
    // Image files use BT.601 whatever their size, unless they say otherwise.
    if decoded.frame.color_space() == ffmpeg::color::Space::Unspecified {
        frame.matrix = 1;
    }
    Ok(frame)
}

/// What a file holds, for import: its picture if it has one (cover art in a
/// music file doesn't count), else its sound.
pub fn probe(path: &Path) -> Result<crate::project::session::Probe, Error> {
    use crate::project::Time;
    init()?;
    let input = ffmpeg::format::input(path)?;
    let has_picture = input.streams().any(|s| {
        s.parameters().medium() == ffmpeg::media::Type::Video
            && !s.disposition().contains(ffmpeg::format::stream::Disposition::ATTACHED_PIC)
    });
    if has_picture {
        let (_, info) = Media::open(path)?;
        let still = is_still(&input);
        return Ok(crate::project::session::Probe {
            path: path.to_path_buf(),
            duration: Time::from_secs_f64(if still { STILL_SECS } else { info.duration }),
            has_video: true,
            has_audio: info.audio_codec.is_some(),
            width: info.width,
            height: info.height,
            fps: info.fps,
            still,
            aspect: info.aspect,
        });
    }
    let stream = input.streams().best(ffmpeg::media::Type::Audio).ok_or(Error::StreamNotFound)?;
    let duration = if stream.duration() > 0 {
        stream.duration() as f64 * f64::from(stream.time_base())
    } else {
        input.duration().max(0) as f64 / f64::from(ffmpeg::ffi::AV_TIME_BASE)
    };
    Ok(crate::project::session::Probe {
        path: path.to_path_buf(),
        duration: Time::from_secs_f64(duration),
        has_video: false,
        has_audio: true,
        width: 0,
        height: 0,
        fps: 0.0,
        still: false,
        aspect: 0.0,
    })
}
