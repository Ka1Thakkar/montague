//! Audio playback. The file's audio track is decoded with FFmpeg on its own
//! demuxer, resampled to the output device's format and played through cpal.
//! While it plays, the position the device has reached is the playback clock
//! that video frames are timed against.
//!
//! [`AudioDecoder`] and [`Shared`] don't touch a device, so they are tested
//! headless; [`Audio`] owns the device stream on a thread of its own.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ffmpeg_next as ffmpeg;
use ffmpeg::software::resampling;
use ffmpeg::{ChannelLayout, format::Sample, format::sample::Type};

use super::decode::Error;

/// Decoded audio kept queued ahead of the device.
const QUEUE_SECS: f64 = 0.5;

/// Silence for a late-starting track is handed out in pieces this long, so
/// a long gap doesn't overfill the queue.
const SILENCE_CHUNK_SECS: f64 = 0.1;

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
        let input = ffmpeg::format::input(path)?;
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
    rate: f64,
    channels: usize,
}

impl Shared {
    pub fn new(rate: u32, channels: u16) -> Self {
        Self {
            queue: VecDeque::new(),
            front: 0.0,
            playing: false,
            ended: true,
            generation: 0,
            heard: None,
            rate: f64::from(rate),
            channels: usize::from(channels),
        }
    }

    /// Restarts at `t` with an empty queue.
    fn reset(&mut self, t: f64, ended: bool) -> u64 {
        self.queue.clear();
        self.front = t;
        self.ended = ended;
        self.heard = None;
        self.generation += 1;
        self.generation
    }

    fn set_playing(&mut self, playing: bool) {
        self.playing = playing;
        self.heard = None;
    }

    /// Device callback body: fills `out` from the queue. `heard_at` is when
    /// the first sample written will reach the listener.
    pub fn fill(&mut self, out: &mut [f32], heard_at: Instant) {
        if !self.playing {
            out.fill(0.0);
            return;
        }
        let frames = out.len() / self.channels;
        let taken = frames.min(self.queue.len() / self.channels);
        for (o, s) in out.iter_mut().zip(self.queue.drain(..taken * self.channels)) {
            *o = s;
        }
        out[taken * self.channels..].fill(0.0);
        // An underrun stalls the clock so video waits for audio, except at
        // the end of the track, where silence counts as playing on.
        let advanced = if self.ended { frames } else { taken };
        let time = self.front;
        self.front += advanced as f64 / self.rate;
        self.heard = Some(Heard { at: heard_at, time, until: self.front });
    }

    /// Media time being heard at `now`.
    pub fn clock(&self, now: Instant) -> f64 {
        match self.heard {
            None => self.front,
            Some(h) if now >= h.at => (h.time + (now - h.at).as_secs_f64()).min(h.until),
            Some(h) => h.time - (h.at - now).as_secs_f64(),
        }
    }

    pub fn push(&mut self, samples: &[f32]) {
        self.queue.extend(samples);
    }

    fn queued_secs(&self) -> f64 {
        self.queue.len() as f64 / self.channels as f64 / self.rate
    }
}

enum FeedCmd {
    Load(Option<Box<AudioDecoder>>, u64),
    Seek(f64, u64),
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
}

impl Audio {
    /// No device: video runs on the wall clock.
    pub fn disabled() -> Self {
        Self { shared: None, feed: None, format: None, active: false, failed: Arc::default() }
    }

    /// Opens the default output device and starts the feeder thread. Falls
    /// back to [`Audio::disabled`] if there is no usable device.
    pub fn start() -> Self {
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let (feed_tx, feed_rx) = mpsc::channel();
        let failed = Arc::new(AtomicBool::new(false));
        let failed_cb = failed.clone();
        let spawned = std::thread::Builder::new()
            .name("preview-audio".into())
            .spawn(move || feeder(ready_tx, feed_rx, failed_cb));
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
        Some(shared.lock().unwrap().reset(t, ended))
    }

    /// Switches to a new clip's audio (or none), positioned at `t`.
    pub fn load(&mut self, decoder: Option<AudioDecoder>, t: f64) {
        self.active = decoder.is_some() && self.shared.is_some();
        if let (Some(generation), Some(feed)) = (self.reset(t, !self.active), &self.feed) {
            let _ = feed.send(FeedCmd::Load(decoder.map(Box::new), generation));
            if self.active {
                let _ = feed.send(FeedCmd::Seek(t, generation));
            }
        }
    }

    pub fn seek(&self, t: f64) {
        if !self.active {
            return;
        }
        if let (Some(generation), Some(feed)) = (self.reset(t, false), &self.feed) {
            let _ = feed.send(FeedCmd::Seek(t, generation));
        }
    }

    pub fn set_playing(&self, playing: bool) {
        if let Some(shared) = &self.shared {
            shared.lock().unwrap().set_playing(playing);
        }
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
fn feeder(ready: mpsc::SyncSender<Ready>, rx: Receiver<FeedCmd>, failed: Arc<AtomicBool>) {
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
                        Ok(mut s) => s.fill(out, heard_at),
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
    let (stream, shared) = match opened {
        Ok((stream, shared, rate, channels)) => {
            let _ = ready.send(Ok((shared.clone(), rate, channels)));
            (stream, shared)
        }
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };

    let mut decoder: Option<Box<AudioDecoder>> = None;
    let mut generation = 0;
    let mut chunk = Vec::new();
    loop {
        let wanted = {
            let s = shared.lock().unwrap();
            decoder.is_some() && s.generation == generation && !s.ended && s.queued_secs() < QUEUE_SECS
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
            Some(FeedCmd::Seek(t, g)) => {
                generation = g;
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
        s.reset(5.0, false);
        s.set_playing(true);
        s
    }

    #[test]
    fn clock_follows_what_the_device_consumed() {
        let mut s = shared();
        s.push(&[0.5; 2 * 300]);
        let t0 = Instant::now();
        let mut out = [1.0; 2 * 100];
        s.fill(&mut out, t0);
        assert!(out.iter().all(|&x| x == 0.5));
        assert!((s.clock(t0) - 5.0).abs() < 1e-9);
        assert!((s.clock(t0 + Duration::from_millis(50)) - 5.05).abs() < 1e-9);
        // Never ahead of what has been delivered.
        assert!((s.clock(t0 + Duration::from_secs(1)) - 5.1).abs() < 1e-9);
    }

    #[test]
    fn underrun_stalls_the_clock_until_the_track_ends() {
        let mut s = shared();
        s.push(&[0.5; 2 * 50]);
        let t0 = Instant::now();
        let mut out = [1.0; 2 * 100];
        s.fill(&mut out, t0);
        assert!(out[100..].iter().all(|&x| x == 0.0), "missing samples are silence");
        assert!((s.front - 5.05).abs() < 1e-9, "only delivered audio advances the clock");
        s.ended = true;
        s.fill(&mut out, t0);
        assert!((s.front - 5.15).abs() < 1e-9, "after the end, silence keeps time");
    }

    #[test]
    fn paused_output_is_silent_and_keeps_the_queue() {
        let mut s = shared();
        s.push(&[0.5; 2 * 50]);
        s.set_playing(false);
        let mut out = [1.0; 2 * 10];
        s.fill(&mut out, Instant::now());
        assert!(out.iter().all(|&x| x == 0.0));
        assert_eq!(s.queue.len(), 100);
        assert!((s.clock(Instant::now()) - 5.0).abs() < 1e-9);
    }

    #[test]
    fn reset_drops_queued_audio_and_bumps_the_generation() {
        let mut s = shared();
        s.push(&[0.5; 20]);
        let g = s.generation;
        assert_eq!(s.reset(1.0, false), g + 1);
        assert!(s.queue.is_empty());
        assert!((s.clock(Instant::now()) - 1.0).abs() < 1e-9);
    }
}
