//! Audio playback. The file's audio track is decoded with FFmpeg on its own
//! demuxer, resampled to the output device's format and played through cpal.
//! While it plays, the position the device has reached is the playback clock
//! that video frames are timed against.
//!
//! While paused, each seek plays a short snippet from the new position
//! (scrub audio), so scrubbing and frame stepping are audible.
//!
//! [`AudioDecoder`] and [`Shared`] don't touch a device, so they are tested
//! headless; [`Audio`] owns the device stream on a thread of its own.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ffmpeg_next as ffmpeg;
use ffmpeg::software::resampling;
use ffmpeg::{ChannelLayout, format::Sample, format::sample::Type};

use super::decode::Error;
use super::stretch::Stretch;

/// Decoded audio kept queued ahead of the device.
const QUEUE_SECS: f64 = 0.5;

/// While paused, only enough is queued for a scrub snippet.
const SCRUB_QUEUE_SECS: f64 = 0.15;

/// Length of the snippet a seek plays while paused: long enough to hear a
/// word fragment, short enough that a fast drag stays responsive.
const SCRUB_SECS: f64 = 0.08;

/// Snippet fades, so starting and cutting it off doesn't click.
const SCRUB_FADE_IN_SECS: f64 = 0.004;
const SCRUB_FADE_OUT_SECS: f64 = 0.02;

/// A cut-off signal fades to silence over this long instead of stepping.
const RELEASE_SECS: f64 = 0.005;

/// Volume changes ramp over this long instead of jumping (which clicks).
const VOLUME_RAMP_SECS: f64 = 0.02;

/// Output volume, 0.0 to 1.0, shared lock-free with the device callback.
pub struct Volume(AtomicU32);

impl Volume {
    pub fn new(volume: f32) -> Self {
        Self(AtomicU32::new(volume.clamp(0.0, 1.0).to_bits()))
    }

    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }

    pub fn set(&self, volume: f32) {
        let volume = if volume.is_finite() { volume.clamp(0.0, 1.0) } else { 0.0 };
        self.0.store(volume.to_bits(), Ordering::Relaxed);
    }
}

impl Default for Volume {
    fn default() -> Self {
        Self::new(1.0)
    }
}

/// Silence for a late-starting track is handed out in pieces this long, so
/// a long gap doesn't overfill the queue.
const SILENCE_CHUNK_SECS: f64 = 0.1;

/// What the audio output plays: one file's track, or a timeline's mix.
/// Output is interleaved `f32` at the device's rate and channel count.
pub trait AudioSource: Send {
    /// Positions the source so the next samples read start at `t` seconds.
    fn seek(&mut self, t: f64) -> Result<(), Error>;
    /// Appends the next chunk to `out`; false at the end.
    fn read(&mut self, out: &mut Vec<f32>) -> Result<bool, Error>;
}

impl AudioSource for AudioDecoder {
    fn seek(&mut self, t: f64) -> Result<(), Error> {
        AudioDecoder::seek(self, t)
    }

    fn read(&mut self, out: &mut Vec<f32>) -> Result<bool, Error> {
        AudioDecoder::read(self, out)
    }
}

/// Decodes one audio stream to interleaved `f32` at a fixed rate and channel
/// count, on the video's timeline (the video stream's first frame is 0).
pub struct AudioDecoder {
    input: ffmpeg::format::context::Input,
    decoder: ffmpeg::decoder::Audio,
    stream_index: usize,
    time_base: f64,
    origin: f64,
    rate: u32,
    channels: u16,
    resampler: Option<(Sample, i32, u32, resampling::Context)>,
    eof_sent: bool,
    /// Set by a seek: the next output must start exactly here, so samples
    /// before it are dropped and a late start is padded with silence.
    target: Option<f64>,
    /// Frames of silence still owed before `held` (a late-starting track).
    silence: usize,
    /// Decoded samples waiting behind that silence.
    held: Vec<f32>,
}

impl AudioDecoder {
    /// Opens the best audio stream, or `None` when the file has none.
    /// Returns the codec name alongside.
    pub fn open(path: &Path, origin: f64, rate: u32, channels: u16) -> Result<Option<(Self, String)>, Error> {
        Self::open_with(path, Some(origin), rate, channels)
    }

    /// Like [`AudioDecoder::open`], working out the timeline origin from the
    /// file's own video stream (the same zero the video decoder uses).
    pub fn open_aligned(path: &Path, rate: u32, channels: u16) -> Result<Option<(Self, String)>, Error> {
        Self::open_with(path, None, rate, channels)
    }

    fn open_with(path: &Path, origin: Option<f64>, rate: u32, channels: u16) -> Result<Option<(Self, String)>, Error> {
        let input = ffmpeg::format::input(path)?;
        let origin = origin.unwrap_or_else(|| {
            input.streams().best(ffmpeg::media::Type::Video).map_or(0.0, |v| match v.start_time() {
                ffmpeg::ffi::AV_NOPTS_VALUE => 0.0,
                start => start as f64 * f64::from(v.time_base()),
            })
        });
        let Some(stream) = input.streams().best(ffmpeg::media::Type::Audio) else {
            return Ok(None);
        };
        let stream_index = stream.index();
        let tb = stream.time_base();
        let time_base = tb.numerator() as f64 / tb.denominator() as f64;
        let context = ffmpeg::codec::context::Context::from_parameters(stream.parameters())?;
        let decoder = context.decoder().audio()?;
        let codec = decoder.codec().map(|c| c.name().to_string()).unwrap_or_default();
        Ok(Some((
            Self {
                input,
                decoder,
                stream_index,
                time_base,
                origin,
                rate,
                channels,
                resampler: None,
                eof_sent: false,
                target: Some(0.0),
                silence: 0,
                held: Vec::new(),
            },
            codec,
        )))
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    pub fn channels(&self) -> u16 {
        self.channels
    }

    /// Positions the decoder so the next samples read start at timeline `t`.
    pub fn seek(&mut self, t: f64) -> Result<(), Error> {
        let ts = ((t.max(0.0) + self.origin) * f64::from(ffmpeg::ffi::AV_TIME_BASE)) as i64;
        self.input.seek(ts, ..ts)?;
        self.decoder.flush();
        self.resampler = None;
        self.eof_sent = false;
        self.target = Some(t.max(0.0));
        self.silence = 0;
        self.held.clear();
        Ok(())
    }

    /// Appends the next decoded chunk to `out`. Returns false at the end of
    /// the stream. A call may append nothing (e.g. a chunk before the target).
    pub fn read(&mut self, out: &mut Vec<f32>) -> Result<bool, Error> {
        if self.silence > 0 {
            let n = self.silence.min((SILENCE_CHUNK_SECS * f64::from(self.rate)) as usize);
            out.extend(std::iter::repeat_n(0.0, n * usize::from(self.channels)));
            self.silence -= n;
            return Ok(true);
        }
        if !self.held.is_empty() {
            out.append(&mut self.held);
            return Ok(true);
        }
        let mut frame = ffmpeg::frame::Audio::empty();
        loop {
            match self.decoder.receive_frame(&mut frame) {
                Ok(()) => {
                    let time = frame.timestamp().map(|ts| ts as f64 * self.time_base - self.origin);
                    let start = out.len();
                    self.resample(&mut frame, out)?;
                    self.align(time, out, start);
                    return Ok(true);
                }
                Err(Error::Eof) => return self.flush(out),
                Err(Error::Other { errno }) if errno == ffmpeg::util::error::EAGAIN => {}
                Err(e) => return Err(e),
            }
            if self.eof_sent {
                return self.flush(out);
            }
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

    /// At the end of the stream, drains what the resampler still holds.
    /// Returns true if that produced anything (the next call then ends).
    fn flush(&mut self, out: &mut Vec<f32>) -> Result<bool, Error> {
        let Some((_, _, _, mut ctx)) = self.resampler.take() else { return Ok(false) };
        let mut rest =
            ffmpeg::frame::Audio::new(Sample::F32(Type::Packed), 8192, ChannelLayout::default(i32::from(self.channels)));
        ctx.flush(&mut rest)?;
        let start = out.len();
        append_packed(&rest, self.channels, out);
        Ok(out.len() > start)
    }

    fn resample(&mut self, frame: &mut ffmpeg::frame::Audio, out: &mut Vec<f32>) -> Result<(), Error> {
        let channels = i32::from(frame.channels()).max(1);
        if frame.channel_layout().is_empty() {
            frame.set_channel_layout(ChannelLayout::default(channels));
        }
        let (format, rate) = (frame.format(), frame.rate());
        let stale = !matches!(&self.resampler, Some((f, c, r, _)) if *f == format && *c == channels && *r == rate);
        if stale {
            let ctx = resampling::Context::get(
                format,
                frame.channel_layout(),
                rate,
                Sample::F32(Type::Packed),
                ChannelLayout::default(i32::from(self.channels)),
                self.rate,
            )?;
            self.resampler = Some((format, channels, rate, ctx));
        }
        let (_, _, _, ctx) = self.resampler.as_mut().expect("resampler set above");
        // Room for the rate change plus whatever the resampler buffered.
        let capacity = frame.samples() * self.rate as usize / rate.max(1) as usize + 256;
        let mut converted = ffmpeg::frame::Audio::new(
            Sample::F32(Type::Packed),
            capacity,
            ChannelLayout::default(i32::from(self.channels)),
        );
        ctx.run(frame, &mut converted)?;
        append_packed(&converted, self.channels, out);
        Ok(())
    }

    /// After a seek, trims or pads the chunk at `out[start..]`, which begins
    /// at `time`, so the output starts exactly at the seek target.
    fn align(&mut self, time: Option<f64>, out: &mut Vec<f32>, start: usize) {
        let Some(target) = self.target else { return };
        let Some(time) = time else {
            self.target = None;
            return;
        };
        let ch = usize::from(self.channels);
        let offset = ((target - time) * f64::from(self.rate)).round() as i64;
        if offset > 0 {
            let available = (out.len() - start) / ch;
            let drop = (offset as usize).min(available);
            out.drain(start..start + drop * ch);
            if drop < offset as usize {
                // The whole chunk is before the target; keep looking.
                return;
            }
        } else if offset < 0 {
            // Starts late: owe the whole gap as silence, handed out by later
            // reads ahead of this chunk.
            self.silence = (-offset) as usize;
            self.held = out.split_off(start);
        }
        self.target = None;
    }
}

fn append_packed(frame: &ffmpeg::frame::Audio, channels: u16, out: &mut Vec<f32>) {
    let len = frame.samples() * usize::from(channels);
    if len == 0 {
        return;
    }
    let bytes = &frame.data(0)[..len * 4];
    out.extend(bytes.as_chunks::<4>().0.iter().map(|b| f32::from_ne_bytes(*b)));
}

/// When the device will play the queue's media time `time`, and how far the
/// audio delivered so far reaches.
#[derive(Clone, Copy)]
struct Heard {
    at: Instant,
    time: f64,
    until: f64,
}

/// State shared by the player, the feeder thread and the device callback.
pub struct Shared {
    queue: VecDeque<f32>,
    /// Timeline time of the first sample in `queue`.
    front: f64,
    playing: bool,
    /// No more samples are coming: play silence and keep the clock moving.
    ended: bool,
    /// Bumped on every reset, so the feeder drops a chunk it decoded for a
    /// position that no longer applies.
    generation: u64,
    heard: Option<Heard>,
    /// Frames of scrub snippet still to play while paused, of `scrub_len`.
    scrub_left: usize,
    scrub_len: usize,
    /// Gain currently applied, ramping toward the requested volume.
    gain: f32,
    /// The last frame written to the device, per channel.
    last_out: Vec<f32>,
    /// When the signal is cut (new scrub, seek, pause, underrun, end of
    /// track), the output fades from `release_from` to zero over
    /// `release_len` frames instead of stepping to silence, which clicks.
    release_from: Vec<f32>,
    release_left: usize,
    release_len: usize,
    /// The last frame written during playback carried signal, so running
    /// dry now is a cut that needs a release.
    sounding: bool,
    /// Media seconds per second played: what is queued was sped up by this.
    speed: f64,
    /// The loudest sample played in each channel since last asked, before
    /// the volume.
    peaks: Vec<f32>,
    rate: f64,
    channels: usize,
}

impl Shared {
    pub fn new(rate: u32, channels: u16) -> Self {
        let channels = usize::from(channels).max(1);
        Self {
            queue: VecDeque::new(),
            front: 0.0,
            playing: false,
            ended: true,
            generation: 0,
            heard: None,
            scrub_left: 0,
            scrub_len: 0,
            gain: 1.0,
            last_out: vec![0.0; channels],
            release_from: vec![0.0; channels],
            release_left: 0,
            release_len: ((RELEASE_SECS * f64::from(rate)) as usize).max(1),
            sounding: false,
            speed: 1.0,
            peaks: vec![0.0; channels],
            rate: f64::from(rate),
            channels,
        }
    }

    /// Restarts at `t` with an empty queue, for sound at `speed`.
    fn reset(&mut self, t: f64, speed: f64, ended: bool) -> u64 {
        self.release();
        self.speed = speed;
        self.queue.clear();
        self.front = t;
        self.ended = ended;
        self.heard = None;
        self.scrub_left = 0;
        self.generation += 1;
        self.generation
    }

    fn set_playing(&mut self, playing: bool) {
        self.release();
        self.playing = playing;
        self.heard = None;
        self.scrub_left = 0;
    }

    /// Restarts at `t` and plays a short snippet from there while paused.
    fn scrub(&mut self, t: f64) -> u64 {
        let generation = self.reset(t, 1.0, false);
        self.scrub_len = (SCRUB_SECS * self.rate) as usize;
        self.scrub_left = self.scrub_len;
        generation
    }

    /// The signal stops here: fade out from whatever was last written.
    fn release(&mut self) {
        self.sounding = false;
        if self.last_out.iter().any(|&x| x != 0.0) {
            self.release_from.copy_from_slice(&self.last_out);
            self.release_left = self.release_len;
        }
    }

    /// Adds the fading tail of a cut signal to one output frame, and
    /// remembers the frame for the next release.
    fn finish_frame(&mut self, frame: &mut [f32]) {
        if self.release_left > 0 {
            let k = self.release_left as f32 / self.release_len as f32;
            for (o, r) in frame.iter_mut().zip(&self.release_from) {
                *o += r * k;
            }
            self.release_left -= 1;
        }
        self.last_out.copy_from_slice(frame);
    }

    /// Device callback body: fills `out` from the queue at `volume`.
    /// `heard_at` is when the first sample written will reach the listener.
    pub fn fill(&mut self, out: &mut [f32], heard_at: Instant, volume: f32) {
        if !self.playing {
            self.fill_scrub(out, volume);
            return;
        }
        let ch = self.channels;
        let frames = out.len() / ch;
        let step = (1.0 / (VOLUME_RAMP_SECS * self.rate)) as f32;
        if self.heard.is_none() {
            // Just started: begin at the requested volume, no ramp.
            self.gain = volume;
        }
        let mut taken = 0;
        for frame in out.chunks_exact_mut(ch) {
            if self.queue.len() >= ch {
                self.gain = ramp(self.gain, volume, step);
                for ((o, s), peak) in frame.iter_mut().zip(self.queue.drain(..ch)).zip(&mut self.peaks) {
                    *o = s * self.gain;
                    *peak = peak.max(s.abs());
                }
                taken += 1;
                self.sounding = true;
            } else {
                if self.sounding {
                    // Ran dry (underrun or end of track): fade out from the
                    // last sample.
                    self.release();
                    self.sounding = false;
                }
                frame.fill(0.0);
            }
            self.finish_frame(frame);
        }
        out[frames * ch..].fill(0.0);
        // An underrun stalls the clock so video waits for audio, except at
        // the end of the track, where silence counts as playing on.
        let advanced = if self.ended { frames } else { taken };
        let time = self.front;
        self.front += advanced as f64 / self.rate * self.speed;
        self.heard = Some(Heard { at: heard_at, time, until: self.front });
    }

    /// Paused: plays what is queued of the scrub snippet, faded at both
    /// ends, then silence. The clock doesn't move.
    fn fill_scrub(&mut self, out: &mut [f32], volume: f32) {
        self.gain = volume;
        let ch = self.channels;
        let fade_in = (SCRUB_FADE_IN_SECS * self.rate).max(1.0) as f32;
        let fade_out = (SCRUB_FADE_OUT_SECS * self.rate).max(1.0) as f32;
        let frames = out.len() / ch;
        for frame in out.chunks_exact_mut(ch) {
            frame.fill(0.0);
            let played = self.scrub_len - self.scrub_left;
            if self.scrub_left > 0 && self.queue.len() >= ch {
                let envelope = (played as f32 / fade_in).min(self.scrub_left as f32 / fade_out).min(1.0);
                for (o, s) in frame.iter_mut().zip(self.queue.drain(..ch)) {
                    *o = s * envelope * volume;
                }
                self.scrub_left -= 1;
            } else if self.scrub_left > 0 && played > 0 {
                // Ran dry part way (end of track, or decoding fell behind):
                // end the snippet with a fade rather than a cut.
                self.scrub_left = 0;
                self.release();
            }
            self.finish_frame(frame);
        }
        out[frames * ch..].fill(0.0);
    }

    /// Media time being heard at `now`.
    pub fn clock(&self, now: Instant) -> f64 {
        match self.heard {
            None => self.front,
            Some(h) if now >= h.at => (h.time + (now - h.at).as_secs_f64() * self.speed).min(h.until),
            Some(h) => h.time - (h.at - now).as_secs_f64() * self.speed,
        }
    }

    pub fn push(&mut self, samples: &[f32]) {
        self.queue.extend(samples);
    }

    fn queued_secs(&self) -> f64 {
        self.queue.len() as f64 / self.channels as f64 / self.rate
    }

    /// How much the feeder should keep queued.
    fn queue_target_secs(&self) -> f64 {
        if self.playing {
            QUEUE_SECS
        } else if self.scrub_left > 0 {
            SCRUB_QUEUE_SECS
        } else {
            0.0
        }
    }
}

/// Moves `from` toward `to` by at most `step`.
fn ramp(from: f32, to: f32, step: f32) -> f32 {
    if (to - from).abs() <= step { to } else { from + step.copysign(to - from) }
}

enum FeedCmd {
    Load(Option<Box<dyn AudioSource>>, u64),
    /// Media time, speed and generation.
    Seek(f64, f64, u64),
}

/// The player's handle on audio output. Inert when there is no device.
pub struct Audio {
    shared: Option<Arc<Mutex<Shared>>>,
    feed: Option<Sender<FeedCmd>>,
    format: Option<(u32, u16)>,
    /// The current clip has an audio track being played.
    active: bool,
    /// Set by the stream's error callback (e.g. the device was unplugged).
    failed: Arc<AtomicBool>,
    /// The queue was moved by a scrub since playback last stopped, so it no
    /// longer starts at the frame on screen.
    scrubbed: bool,
    /// The speed sound is queued at.
    speed: f64,
}

impl Audio {
    /// No device: video runs on the wall clock.
    pub fn disabled() -> Self {
        Self { shared: None, feed: None, format: None, active: false, failed: Arc::default(), scrubbed: false, speed: 1.0 }
    }

    /// Opens the default output device and starts the feeder thread. Falls
    /// back to [`Audio::disabled`] if there is no usable device.
    pub fn start(volume: Arc<Volume>) -> Self {
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let (feed_tx, feed_rx) = mpsc::channel();
        let failed = Arc::new(AtomicBool::new(false));
        let failed_cb = failed.clone();
        let spawned = std::thread::Builder::new()
            .name("preview-audio".into())
            .spawn(move || feeder(ready_tx, feed_rx, failed_cb, volume));
        if let Err(e) = spawned {
            eprintln!("[audio] could not start: {e}");
            return Self::disabled();
        }
        match ready_rx.recv() {
            Ok(Ok((shared, rate, channels))) => Self {
                shared: Some(shared),
                feed: Some(feed_tx),
                format: Some((rate, channels)),
                active: false,
                failed,
                scrubbed: false,
                speed: 1.0,
            },
            Ok(Err(e)) => {
                eprintln!("[audio] no output, playing silently: {e}");
                Self::disabled()
            }
            Err(_) => Self::disabled(),
        }
    }

    /// Output sample rate and channel count, if there is a usable device.
    pub fn format(&self) -> Option<(u32, u16)> {
        self.format.filter(|_| !self.failed.load(Ordering::Relaxed))
    }

    /// True once, when the output has just failed. Audio is off from then on
    /// and playback falls back to the wall clock.
    pub fn take_failure(&mut self) -> bool {
        if self.format.is_some() && self.failed.load(Ordering::Relaxed) {
            self.format = None;
            self.active = false;
            return true;
        }
        false
    }

    fn reset(&self, t: f64, ended: bool) -> Option<u64> {
        let shared = self.shared.as_ref()?;
        Some(shared.lock().unwrap().reset(t, self.speed, ended))
    }

    /// Switches to new audio (or none), positioned at `t`.
    pub fn load(&mut self, decoder: Option<Box<dyn AudioSource>>, t: f64) {
        self.active = decoder.is_some() && self.shared.is_some();
        if let (Some(generation), Some(feed)) = (self.reset(t, !self.active), &self.feed) {
            let _ = feed.send(FeedCmd::Load(decoder, generation));
            if self.active {
                let _ = feed.send(FeedCmd::Seek(t, self.speed, generation));
            }
        }
    }

    pub fn seek(&mut self, t: f64) {
        if !self.active {
            return;
        }
        self.scrubbed = false;
        if let (Some(generation), Some(feed)) = (self.reset(t, false), &self.feed) {
            let _ = feed.send(FeedCmd::Seek(t, self.speed, generation));
        }
    }

    /// Moves to `t` while paused and plays a short snippet from there.
    pub fn scrub(&mut self, t: f64) {
        if !self.active {
            return;
        }
        let Some(shared) = &self.shared else { return };
        let generation = shared.lock().unwrap().scrub(t);
        self.scrubbed = true;
        self.speed = 1.0;
        if let Some(feed) = &self.feed {
            let _ = feed.send(FeedCmd::Seek(t, self.speed, generation));
        }
    }

    /// Starts playing from the frame at `t` on screen, at `speed` with the
    /// pitch kept.
    pub fn play_from(&mut self, t: f64, speed: f64) {
        // A scrub snippet consumed audio past `t`, and sound queued at
        // another speed is no use: start again from `t`.
        if self.scrubbed || self.speed != speed {
            self.speed = speed;
            self.seek(t);
        }
        self.set_playing(true);
    }

    pub fn set_playing(&self, playing: bool) {
        if let Some(shared) = &self.shared {
            shared.lock().unwrap().set_playing(playing);
        }
    }

    /// The loudest left and right samples played since last asked, 1 being
    /// full scale; `None` when no sound can play.
    pub fn take_peaks(&self) -> Option<[f32; 2]> {
        if !self.active {
            return None;
        }
        let mut shared = self.shared.as_ref()?.lock().unwrap();
        let left = shared.peaks[0];
        let right = shared.peaks.get(1).copied().unwrap_or(left);
        shared.peaks.fill(0.0);
        Some([left, right])
    }

    /// The playback clock while audio is playing, else `None`.
    pub fn clock(&self, now: Instant) -> Option<f64> {
        if !self.active {
            return None;
        }
        let shared = self.shared.as_ref()?.lock().unwrap();
        shared.playing.then(|| shared.clock(now))
    }
}

type Ready = Result<(Arc<Mutex<Shared>>, u32, u16), String>;

/// Owns the device stream (it can't move between threads on every platform)
/// and keeps the queue topped up.
fn feeder(ready: mpsc::SyncSender<Ready>, rx: Receiver<FeedCmd>, failed: Arc<AtomicBool>, volume: Arc<Volume>) {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

    let opened = (|| {
        let device = cpal::default_host().default_output_device().ok_or("no output device")?;
        let config = device.default_output_config().map_err(|e| e.to_string())?.config();
        let shared = Arc::new(Mutex::new(Shared::new(config.sample_rate, config.channels)));
        let callback_shared = shared.clone();
        let stream = device
            .build_output_stream::<f32, _, _>(
                config,
                move |out, info| {
                    let ts = info.timestamp();
                    let latency = ts.playback.checked_duration_since(ts.callback).unwrap_or_default();
                    let heard_at = Instant::now() + latency;
                    // Never block the audio thread: on contention, a moment
                    // of silence beats a glitch.
                    match callback_shared.try_lock() {
                        Ok(mut s) => s.fill(out, heard_at, volume.get()),
                        Err(_) => out.fill(0.0),
                    }
                },
                move |_| failed.store(true, Ordering::Relaxed),
                None,
            )
            .map_err(|e| e.to_string())?;
        stream.play().map_err(|e| e.to_string())?;
        Ok::<_, String>((stream, shared, config.sample_rate, config.channels))
    })();
    let (stream, shared, rate, channels) = match opened {
        Ok((stream, shared, rate, channels)) => {
            let _ = ready.send(Ok((shared.clone(), rate, channels)));
            (stream, shared, rate, channels)
        }
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };

    let mut decoder: Option<Box<dyn AudioSource>> = None;
    let mut generation = 0;
    let mut chunk = Vec::new();
    // Away from normal speed: what changes it, and what it made.
    let mut stretch: Option<Stretch> = None;
    let mut stretched = Vec::new();
    loop {
        let wanted = {
            let s = shared.lock().unwrap();
            decoder.is_some() && s.generation == generation && !s.ended && s.queued_secs() < s.queue_target_secs()
        };
        let cmd = if wanted {
            rx.try_recv().ok()
        } else {
            match rx.recv_timeout(Duration::from_millis(20)) {
                Ok(cmd) => Some(cmd),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        };
        match cmd {
            Some(FeedCmd::Load(d, g)) => {
                decoder = d;
                generation = g;
                continue;
            }
            Some(FeedCmd::Seek(t, speed, g)) => {
                generation = g;
                stretch = (speed != 1.0).then(|| Stretch::new(speed, rate, channels));
                if let Some(d) = decoder.as_mut()
                    && let Err(e) = d.seek(t)
                {
                    eprintln!("[audio] seek failed: {e}");
                    end(&shared, generation);
                }
                continue;
            }
            None if !wanted => continue,
            None => {}
        }
        let Some(d) = decoder.as_mut() else { continue };
        chunk.clear();
        let more = d.read(&mut chunk).unwrap_or_else(|e| {
            eprintln!("[audio] decode failed: {e}");
            false
        });
        if let Some(stretch) = stretch.as_mut() {
            stretched.clear();
            stretch.push(&chunk, &mut stretched);
            if !more {
                stretch.finish(&mut stretched);
            }
            std::mem::swap(&mut chunk, &mut stretched);
        }
        let mut s = shared.lock().unwrap();
        if s.generation == generation {
            s.push(&chunk);
            if !more {
                s.ended = true;
            }
        }
    }
    drop(stream);
}

fn end(shared: &Mutex<Shared>, generation: u64) {
    let mut s = shared.lock().unwrap();
    if s.generation == generation {
        s.ended = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shared() -> Shared {
        let mut s = Shared::new(1000, 2);
        s.reset(5.0, 1.0, false);
        s.set_playing(true);
        s
    }

    #[test]
    fn clock_follows_what_the_device_consumed() {
        let mut s = shared();
        s.push(&[0.5; 2 * 300]);
        let t0 = Instant::now();
        let mut out = [1.0; 2 * 100];
        s.fill(&mut out, t0, 1.0);
        assert!(out.iter().all(|&x| x == 0.5));
        assert!((s.clock(t0) - 5.0).abs() < 1e-9);
        assert!((s.clock(t0 + Duration::from_millis(50)) - 5.05).abs() < 1e-9);
        // Never ahead of what has been delivered.
        assert!((s.clock(t0 + Duration::from_secs(1)) - 5.1).abs() < 1e-9);
    }

    #[test]
    fn at_twice_the_speed_the_clock_covers_twice_the_time() {
        let mut s = Shared::new(1000, 2);
        s.reset(5.0, 2.0, false);
        s.set_playing(true);
        s.push(&[0.5; 2 * 300]);
        let t0 = Instant::now();
        s.fill(&mut [0.0; 2 * 100], t0, 1.0);
        assert!((s.clock(t0 + Duration::from_millis(50)) - 5.1).abs() < 1e-9);
        assert!((s.clock(t0 + Duration::from_secs(1)) - 5.2).abs() < 1e-9);
        // A scrub is always heard at normal speed.
        s.scrub(1.0);
        assert_eq!(s.speed, 1.0);
    }

    #[test]
    fn peaks_are_of_the_sound_before_the_volume() {
        let mut s = shared();
        s.push(&[0.25, -0.75].repeat(100));
        s.fill(&mut [0.0; 2 * 100], Instant::now(), 0.0);
        assert_eq!(s.peaks, [0.25, 0.75]);
    }

    #[test]
    fn underrun_stalls_the_clock_until_the_track_ends() {
        let mut s = shared();
        s.push(&[0.5; 2 * 50]);
        let t0 = Instant::now();
        let mut out = [1.0; 2 * 100];
        s.fill(&mut out, t0, 1.0);
        // Stereo at 1 kHz: frame 50 is out[100..102]. The 5 ms release fades
        // out over 5 frames, then silence.
        assert!(out[100] > 0.0 && out[108] < out[100], "fades instead of cutting");
        assert!(out[110..].iter().all(|&x| x == 0.0), "then silence");
        assert!((s.front - 5.05).abs() < 1e-9, "only delivered audio advances the clock");
        s.ended = true;
        s.fill(&mut out, t0, 1.0);
        assert!((s.front - 5.15).abs() < 1e-9, "after the end, silence keeps time");
    }

    #[test]
    fn paused_output_is_silent_and_keeps_the_queue() {
        let mut s = shared();
        s.push(&[0.5; 2 * 50]);
        s.set_playing(false);
        let mut out = [1.0; 2 * 10];
        s.fill(&mut out, Instant::now(), 1.0);
        assert!(out.iter().all(|&x| x == 0.0));
        assert_eq!(s.queue.len(), 100);
        assert!((s.clock(Instant::now()) - 5.0).abs() < 1e-9);
    }

    #[test]
    fn a_paused_seek_plays_a_short_faded_snippet() {
        let mut s = Shared::new(1000, 1);
        s.scrub(2.0);
        s.push(&[1.0; 500]);
        let mut out = [0.5; 200];
        s.fill(&mut out, Instant::now(), 1.0);
        let len = (SCRUB_SECS * 1000.0) as usize;
        assert!(out[0] < 0.5, "fades in");
        assert!((out[len / 2] - 1.0).abs() < 1e-6, "full level mid-snippet");
        assert!(out[len - 1] < 0.1, "fades out");
        assert!(out[len..].iter().all(|&x| x == 0.0), "then silence");
        assert_eq!(s.queue.len(), 500 - len);
        assert!((s.clock(Instant::now()) - 2.0).abs() < 1e-9, "scrubbing doesn't move the clock");
        // Nothing more is scrubbed after pausing.
        s.set_playing(false);
        s.fill(&mut out, Instant::now(), 1.0);
        assert!(out.iter().all(|&x| x.abs() < 0.01));
    }

    #[test]
    fn a_new_scrub_fades_out_the_snippet_it_interrupts() {
        let mut s = Shared::new(1000, 1);
        s.scrub(1.0);
        s.push(&[1.0; 200]);
        let mut out = [0.0; 40];
        s.fill(&mut out, Instant::now(), 1.0);
        assert!((out[39] - 1.0).abs() < 1e-6, "mid-snippet at full level");
        // Interrupted at full level; the new snippet's audio isn't decoded yet.
        s.scrub(2.0);
        s.fill(&mut out, Instant::now(), 1.0);
        assert!(out[0] > 0.5, "no step to silence");
        assert!(out.windows(2).all(|w| w[1] <= w[0]), "decays smoothly");
        assert!(out[10..].iter().all(|&x| x == 0.0));
    }

    #[test]
    fn a_snippet_cut_short_by_the_end_of_the_track_fades_out() {
        let mut s = Shared::new(1000, 1);
        s.scrub(1.0);
        // Only 30 ms of audio left, less than a snippet.
        s.push(&[1.0; 30]);
        s.ended = true;
        let mut out = [0.0; 60];
        s.fill(&mut out, Instant::now(), 1.0);
        assert!((out[29] - 1.0).abs() < 1e-6);
        assert!(out[30] > 0.5 && out[34] < out[30], "fades after the last sample");
        assert!(out[40..].iter().all(|&x| x == 0.0));
        assert_eq!(s.scrub_left, 0);
    }

    #[test]
    fn a_snippet_waits_for_decoded_audio() {
        let mut s = Shared::new(1000, 1);
        s.scrub(0.0);
        let mut out = [0.5; 20];
        s.fill(&mut out, Instant::now(), 1.0);
        assert!(out.iter().all(|&x| x == 0.0));
        assert_eq!(s.scrub_left, (SCRUB_SECS * 1000.0) as usize, "nothing played yet");
    }

    #[test]
    fn volume_ramps_instead_of_jumping() {
        let mut s = shared();
        s.push(&[1.0; 2 * 100]);
        let mut out = [0.0; 2 * 50];
        s.fill(&mut out, Instant::now(), 1.0);
        assert!(out.iter().all(|&x| (x - 1.0).abs() < 1e-6));
        // Muting at 1 kHz with a 20 ms ramp: down over 20 frames.
        s.fill(&mut out, Instant::now(), 0.0);
        assert!(out[0] > 0.9 && out[0] < 1.0);
        assert!(out[2 * 10] > 0.0 && out[2 * 10] < 1.0);
        assert!(out[2 * 30..].iter().all(|&x| x == 0.0));
    }

    #[test]
    fn volume_is_clamped() {
        let v = Volume::new(0.5);
        v.set(3.0);
        assert_eq!(v.get(), 1.0);
        v.set(f32::NAN);
        assert_eq!(v.get(), 0.0);
    }

    #[test]
    fn reset_drops_queued_audio_and_bumps_the_generation() {
        let mut s = shared();
        s.push(&[0.5; 20]);
        let g = s.generation;
        assert_eq!(s.reset(1.0, 1.0, false), g + 1);
        assert!(s.queue.is_empty());
        assert!((s.clock(Instant::now()) - 1.0).abs() < 1e-9);
    }
}
