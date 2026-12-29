//! The file a recording of the screen goes into, written as it comes in.
//!
//! The screen gives a picture only when something on it changed, and this
//! file has one every 60th of a second whatever happens, so that it has a
//! frame rate like any other and seeks quickly. A picture that stays takes
//! next to no room. Until it is finished the file is in short pieces that
//! can be read without its end, so a crash loses seconds.
//!
//! Independent of the screen, so it is tested headless.

use std::path::Path;

use ffmpeg_next as ffmpeg;
use ffmpeg::format::Pixel;
use ffmpeg::format::sample::{self, Sample};
use ffmpeg::{ChannelLayout, Dictionary, Packet, Rational, codec, encoder, format, frame};

/// Pictures a second.
pub const FPS: i32 = 60;
/// The sound it takes: this many samples a second, left and right in turn.
pub const SAMPLE_RATE: u32 = 48_000;
const CHANNELS: usize = 2;

/// Pictures from one that stands on its own to the next. Few, as recordings
/// are previewed without a proxy, and going to a moment decodes from the
/// last of those.
const GROUP: u32 = 15;
/// For hardware encoders, which take a bit rate. Bits for each pixel.
const BITS: f64 = 0.07;
const SOUND_BIT_RATE: usize = 192_000;
/// Sound this long overdue isn't coming, seconds: silence is written.
const OVERDUE: f64 = 1.0;

/// Keeps sound where it was heard: says how much silence to put before what
/// comes next, or how much of it to leave out.
pub(crate) struct Placed {
    /// Samples (of each channel) there are so far.
    pub(crate) length: i64,
    /// How far off it may be before that is put right. Clocks and the
    /// arrival of sound waver by less.
    slack: i64,
}

impl Placed {
    pub(crate) fn new(rate: u32) -> Self {
        Self { length: 0, slack: i64::from(rate) / 25 }
    }

    /// For `count` samples that belong at `at`: the silence before them, and
    /// how many at their start to skip.
    pub(crate) fn put(&mut self, at: i64, count: usize) -> (usize, usize) {
        let off = at - self.length;
        // The first of it goes exactly where it belongs.
        let off = if self.length > 0 && off.abs() <= self.slack { 0 } else { off };
        let skip = usize::try_from(-off).unwrap_or(0).min(count);
        let silence = usize::try_from(off).unwrap_or(0);
        self.length += (silence + count - skip) as i64;
        (silence, skip)
    }

    /// The silence that makes it at least `length` long.
    pub(crate) fn pad(&mut self, length: i64) -> usize {
        let silence = (length - self.length).max(0);
        self.length += silence;
        silence as usize
    }
}

pub struct Movie {
    file: format::context::Output,
    picture: encoder::Video,
    stream: usize,
    /// What the screen shows now.
    shown: Option<frame::Video>,
    /// Pictures written.
    written: i64,
    sound: Option<Sound>,
    packet: Packet,
}

struct Sound {
    encoder: encoder::Audio,
    stream: usize,
    placed: Placed,
    /// Not encoded yet, interleaved.
    pending: Vec<f32>,
    /// Samples encoded.
    written: i64,
}

impl Movie {
    /// Starts a file at `path` for pictures of this size, which must be even.
    pub fn start(path: &Path, width: u32, height: u32, sound: bool) -> Result<Movie, ffmpeg::Error> {
        crate::preview::decode::init()?;
        let mut file = format::output_as(path, "mp4")?;
        let global_header = file.format().flags().contains(format::Flags::GLOBAL_HEADER);

        let named = ["h264_videotoolbox", "libx264"].iter().find_map(|name| encoder::find_by_name(name));
        let codec = named.or_else(|| encoder::find(codec::Id::H264)).ok_or(ffmpeg::Error::EncoderNotFound)?;
        let stream = file.add_stream(codec)?.index();
        let mut picture = codec::context::Context::new_with_codec(codec).encoder().video()?;
        picture.set_width(width);
        picture.set_height(height);
        picture.set_format(if codec.name() == "h264_videotoolbox" { Pixel::NV12 } else { Pixel::YUV420P });
        picture.set_time_base(Rational(1, FPS));
        picture.set_frame_rate(Some(Rational(FPS, 1)));
        picture.set_gop(GROUP);
        picture.set_max_b_frames(0);
        picture.set_colorspace(ffmpeg::color::Space::BT709);
        picture.set_color_range(ffmpeg::color::Range::MPEG);
        if global_header {
            picture.set_flags(codec::Flags::GLOBAL_HEADER);
        }
        let mut settings = Dictionary::new();
        if codec.name() == "libx264" {
            settings.set("preset", "veryfast");
            settings.set("crf", "18");
        } else {
            settings.set("realtime", "1");
            settings.set("allow_sw", "1");
            picture.set_bit_rate((f64::from(width) * f64::from(height) * f64::from(FPS) * BITS) as usize);
        }
        let picture = picture.open_with(settings)?;
        let mut out = file.stream_mut(stream).ok_or(ffmpeg::Error::StreamNotFound)?;
        out.set_parameters(&picture);
        out.set_avg_frame_rate(Rational(FPS, 1));

        let sound = if sound { Some(Sound::start(&mut file, global_header)?) } else { None };
        let mut settings = Dictionary::new();
        // Pieces of a second, on the disk as soon as they are made, and since
        // FFmpeg 8.1, an ordinary file at the end. (Before that, what comes
        // out can't be read when the header waits, so it stays in pieces.)
        // The header waits for the first of them, so it can say how much of
        // the sound is run-up.
        settings.set("frag_duration", "1000000");
        settings.set("flush_packets", "1");
        let whole = ffmpeg::format::version() >= (62 << 16 | 12 << 8);
        settings.set("movflags", if whole { "+hybrid_fragmented+delay_moov" } else { "+delay_moov+default_base_moof" });
        file.write_header_with(settings)?;
        Ok(Movie { file, picture, stream, shown: None, written: 0, sound, packet: Packet::empty() })
    }

    /// The pixels its pictures have.
    pub fn format(&self) -> Pixel {
        self.picture.format()
    }

    /// The screen shows `frame` from second `at` on. Before 0 is before the
    /// recording starts: it is what it starts with.
    pub fn picture(&mut self, at: f64, frame: frame::Video) -> Result<(), ffmpeg::Error> {
        let tick = (at * f64::from(FPS)).round() as i64;
        if self.shown.is_none() {
            // It was there before, as far as anyone knows.
            self.shown = Some(frame);
            return Ok(());
        }
        self.hold(tick)?;
        self.shown = Some(frame);
        Ok(())
    }

    /// Nothing new was shown up to second `until`, nor heard.
    pub fn fill(&mut self, until: f64) -> Result<(), ffmpeg::Error> {
        self.hold((until * f64::from(FPS)).floor() as i64)?;
        if let Some(sound) = &mut self.sound {
            sound.pad(until - OVERDUE);
            sound.encode(false, &mut self.file, &mut self.packet)?;
        }
        Ok(())
    }

    /// Writes what is shown until there are `ticks` pictures.
    fn hold(&mut self, ticks: i64) -> Result<(), ffmpeg::Error> {
        let Some(shown) = &mut self.shown else { return Ok(()) };
        while self.written < ticks {
            shown.set_pts(Some(self.written));
            self.picture.send_frame(shown)?;
            self.written += 1;
            drain(&mut self.picture, self.stream, Rational(1, FPS), &mut self.file, &mut self.packet)?;
        }
        Ok(())
    }

    /// `samples` were heard from second `at` on.
    pub fn sound(&mut self, at: f64, samples: &[f32]) -> Result<(), ffmpeg::Error> {
        let Some(sound) = &mut self.sound else { return Ok(()) };
        let (silence, skip) = sound.placed.put((at * f64::from(SAMPLE_RATE)).round() as i64, samples.len() / CHANNELS);
        sound.pending.resize(sound.pending.len() + silence * CHANNELS, 0.0);
        sound.pending.extend_from_slice(&samples[skip * CHANNELS..samples.len() / CHANNELS * CHANNELS]);
        sound.encode(false, &mut self.file, &mut self.packet)
    }

    /// Ends it at second `end`, and says how long it is. `None` if nothing
    /// was ever shown.
    pub fn finish(mut self, end: f64) -> Result<Option<f64>, ffmpeg::Error> {
        self.hold(((end * f64::from(FPS)).round() as i64).max(1))?;
        let length = self.written as f64 / f64::from(FPS);
        if let Some(sound) = &mut self.sound {
            sound.pad(length);
            sound.encode(true, &mut self.file, &mut self.packet)?;
            sound.encoder.send_eof()?;
            drain(&mut sound.encoder, sound.stream, Rational(1, SAMPLE_RATE as i32), &mut self.file, &mut self.packet)?;
        }
        self.picture.send_eof()?;
        drain(&mut self.picture, self.stream, Rational(1, FPS), &mut self.file, &mut self.packet)?;
        self.file.write_trailer()?;
        Ok((self.written > 0).then_some(length))
    }
}

impl Sound {
    fn start(file: &mut format::context::Output, global_header: bool) -> Result<Sound, ffmpeg::Error> {
        let codec = encoder::find(codec::Id::AAC).ok_or(ffmpeg::Error::EncoderNotFound)?;
        let stream = file.add_stream(codec)?.index();
        let mut encoder = codec::context::Context::new_with_codec(codec).encoder().audio()?;
        encoder.set_rate(SAMPLE_RATE as i32);
        encoder.set_channel_layout(ChannelLayout::STEREO);
        encoder.set_format(Sample::F32(sample::Type::Planar));
        encoder.set_bit_rate(SOUND_BIT_RATE);
        encoder.set_time_base(Rational(1, SAMPLE_RATE as i32));
        if global_header {
            encoder.set_flags(codec::Flags::GLOBAL_HEADER);
        }
        let encoder = encoder.open_with(Dictionary::new())?;
        file.stream_mut(stream).ok_or(ffmpeg::Error::StreamNotFound)?.set_parameters(&encoder);
        Ok(Sound { encoder, stream, placed: Placed::new(SAMPLE_RATE), pending: Vec::new(), written: 0 })
    }

    fn pad(&mut self, until: f64) {
        let silence = self.placed.pad((until * f64::from(SAMPLE_RATE)).round() as i64);
        self.pending.resize(self.pending.len() + silence * CHANNELS, 0.0);
    }

    /// Encodes what makes whole chunks, or with `last`, all of it.
    fn encode(&mut self, last: bool, file: &mut format::context::Output, packet: &mut Packet) -> Result<(), ffmpeg::Error> {
        let whole = (self.encoder.frame_size() as usize).max(1) * CHANNELS;
        let mut done = 0;
        while self.pending.len() - done >= whole || (last && done < self.pending.len()) {
            let part = &self.pending[done..self.pending.len().min(done + whole)];
            let count = part.len() / CHANNELS;
            let mut frame = frame::Audio::new(self.encoder.format(), count, ChannelLayout::STEREO);
            frame.set_rate(SAMPLE_RATE);
            for c in 0..CHANNELS {
                for (to, from) in frame.plane_mut::<f32>(c).iter_mut().zip(part.iter().skip(c).step_by(CHANNELS)) {
                    *to = *from;
                }
            }
            frame.set_pts(Some(self.written));
            self.written += count as i64;
            done += part.len();
            self.encoder.send_frame(&frame)?;
            drain(&mut self.encoder, self.stream, Rational(1, SAMPLE_RATE as i32), file, packet)?;
        }
        self.pending.drain(..done);
        Ok(())
    }
}

/// Writes what `encoder` has ready to the file.
fn drain(encoder: &mut encoder::Encoder, stream: usize, from: Rational, file: &mut format::context::Output, packet: &mut Packet) -> Result<(), ffmpeg::Error> {
    let to = file.stream(stream).ok_or(ffmpeg::Error::StreamNotFound)?.time_base();
    while encoder.receive_packet(packet).is_ok() {
        // Without one the last picture would be left out (see export.rs).
        if packet.duration() <= 0 {
            packet.set_duration(1);
        }
        packet.set_stream(stream);
        packet.rescale_ts(from, to);
        packet.write_interleaved(file)?;
    }
    Ok(())
}
