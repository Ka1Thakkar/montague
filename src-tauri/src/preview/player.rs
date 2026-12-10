//! Player thread: owns the decoder and the playback clock, and hands decoded
//! frames to the render thread through a latest-frame mailbox. When the clip
//! has audio, the audio output's position is the clock; otherwise the wall
//! clock is.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter};

use super::audio::{Audio, AudioDecoder, Volume};
use super::decode;
use super::frames::FrameSource;
use super::{FrameSlot, RenderMsg, VideoFrame};

pub enum PlayerCmd {
    Open(PathBuf),
    Play,
    Pause,
    Seek(f64),
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Position {
    time: f64,
    playing: bool,
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct SeekTiming {
    target: f64,
    ms: f64,
    decoded_frames: u32,
    exact: bool,
    cached: bool,
}

/// During playback the UI hears about the position at most this often; seeks,
/// play, pause and end of stream are always reported straight away.
const POSITION_INTERVAL: Duration = Duration::from_millis(66);

/// While following the audio clock, re-read it at least this often.
const AUDIO_CLOCK_POLL: Duration = Duration::from_millis(5);

struct Player<R: tauri::Runtime> {
    app: AppHandle<R>,
    render: Sender<RenderMsg>,
    slot: Arc<FrameSlot>,
    /// Bumped by the command sender for every command, so a long seek can
    /// notice it has been superseded.
    generation: Arc<AtomicU64>,
    source: Option<FrameSource>,
    audio: Audio,
    playing: bool,
    /// Wall-clock instant and media time that playback is anchored to, when
    /// there is no audio clock.
    anchor: (Instant, f64),
    /// Decoded and converted, waiting for its presentation time.
    pending: Option<Arc<VideoFrame>>,
    shown: Option<f64>,
    last_position_event: Instant,
    /// Commands taken off the channel but not handled yet, in order.
    backlog: VecDeque<PlayerCmd>,
}

impl<R: tauri::Runtime> Player<R> {
    fn show(&mut self, frame: Arc<VideoFrame>, report: bool) {
        self.shown = Some(frame.pts);
        self.slot.put(frame);
        let _ = self.render.send(RenderMsg::FrameReady);
        if report || self.last_position_event.elapsed() >= POSITION_INTERVAL {
            self.report_position();
        }
    }

    fn report_position(&mut self) {
        self.last_position_event = Instant::now();
        let time = self.shown.unwrap_or(0.0);
        let _ = self.app.emit("preview://position", Position { time, playing: self.playing });
    }

    /// Media time playback has reached: the audio clock while audio plays,
    /// else the wall clock from the anchor.
    fn clock(&mut self, now: Instant) -> (f64, bool) {
        if self.audio.take_failure() {
            self.error("audio output lost; playing without sound".into());
        }
        match self.audio.clock(now) {
            Some(t) => {
                // Keep the wall clock in step, so losing audio mid-play
                // carries on from here.
                self.anchor = (now, t);
                (t, true)
            }
            None => {
                let (at, t) = self.anchor;
                (t + now.saturating_duration_since(at).as_secs_f64(), false)
            }
        }
    }

    fn error(&self, message: String) {
        eprintln!("[preview] {message}");
        let _ = self.app.emit("preview://error", message);
    }

    /// Next command: the backlog first, then the channel.
    fn next_cmd(&mut self, rx: &Receiver<PlayerCmd>, timeout: Option<Duration>) -> Result<Option<PlayerCmd>, ()> {
        if let Some(cmd) = self.backlog.pop_front() {
            return Ok(Some(cmd));
        }
        match timeout {
            None => rx.recv().map(Some).map_err(|_| ()),
            Some(t) => match rx.recv_timeout(t) {
                Ok(cmd) => Ok(Some(cmd)),
                Err(RecvTimeoutError::Timeout) => Ok(None),
                Err(RecvTimeoutError::Disconnected) => Err(()),
            },
        }
    }

    fn handle(&mut self, cmd: PlayerCmd, rx: &Receiver<PlayerCmd>) {
        match cmd {
            PlayerCmd::Open(path) => {
                match FrameSource::open(&path) {
                    Ok((source, mut info)) => {
                        self.playing = false;
                        self.audio.set_playing(false);
                        self.pending = None;
                        self.shown = None;
                        let audio = self.audio.format().and_then(|(rate, channels)| {
                            match AudioDecoder::open(&path, source.media().origin(), rate, channels) {
                                Ok(found) => found,
                                Err(e) => {
                                    self.error(format!("audio unavailable: {e}"));
                                    None
                                }
                            }
                        });
                        info.audio_codec = audio.as_ref().map(|(_, codec)| codec.clone());
                        self.audio.load(audio.map(|(d, _)| d), 0.0);
                        self.source = Some(source);
                        let _ = self.app.emit("preview://loaded", info);
                        self.seek_to(0.0, false);
                    }
                    Err(e) => {
                        // Keep the current clip and playback state intact if
                        // its replacement cannot be opened.
                        self.error(format!("could not open {}: {e}", path.display()));
                    }
                }
            }
            PlayerCmd::Play => {
                if self.source.is_some() && !self.playing {
                    self.playing = true;
                    self.anchor = (Instant::now(), self.shown.unwrap_or(0.0));
                    self.audio.play_from(self.shown.unwrap_or(0.0));
                    self.report_position();
                }
            }
            PlayerCmd::Pause => {
                // Keep any pending (decoded, not yet shown) frame so resuming
                // continues without skipping it.
                if self.playing {
                    self.playing = false;
                    self.audio.set_playing(false);
                    self.report_position();
                }
            }
            PlayerCmd::Seek(mut t) => {
                // Coalesce a burst of scrub events: only seeks directly after
                // this one, so Open/Play/Pause keep their place in the order.
                self.backlog.extend(rx.try_iter());
                while let Some(PlayerCmd::Seek(next)) = self.backlog.front() {
                    t = *next;
                    self.backlog.pop_front();
                }
                // Paused seeks play a scrub snippet; during playback,
                // audio just continues from the new position.
                self.seek_to(t, !self.playing);
            }
        }
    }

    fn seek_to(&mut self, t: f64, scrub: bool) {
        let Some(source) = self.source.as_mut() else { return };
        // Already showing the frame for `t` (e.g. a repeated scrub event).
        let frame = source.frame_duration();
        if self.pending.is_none() && self.shown.is_some_and(|s| t + frame * 0.01 >= s && t < s + frame * 0.99) {
            self.report_position();
            return;
        }
        self.pending = None;
        let start = Instant::now();
        let generation = self.generation.load(Ordering::Acquire);
        let cancelled = || self.generation.load(Ordering::Acquire) != generation;
        let seek = match source.seek_cancellable(t, &cancelled) {
            Ok(Some(seek)) => seek,
            Ok(None) => return,
            Err(e) => return self.error(format!("seek failed: {e}")),
        };
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        let _ = self.app.emit(
            "preview://seek",
            SeekTiming { target: t, ms, decoded_frames: seek.decoded, exact: seek.exact, cached: seek.cached },
        );
        let pts = seek.frame.pts;
        self.show(seek.frame, true);
        self.anchor = (Instant::now(), pts);
        // Audio picks up from the frame on screen, so they start together.
        if scrub {
            self.audio.scrub(pts);
        } else {
            self.audio.seek(pts);
        }
    }

    fn run(mut self, rx: Receiver<PlayerCmd>) {
        loop {
            // Check commands even when decoding is slower than real time and
            // every frame is already overdue. Otherwise Pause/Open/Seek can
            // sit unread until EOF.
            match self.next_cmd(&rx, self.playing.then_some(Duration::ZERO)) {
                Ok(Some(cmd)) => {
                    self.handle(cmd, &rx);
                    continue;
                }
                Ok(None) => {}
                Err(()) => return,
            }

            if self.pending.is_none() {
                // Behind the audio clock: skip frames rather than drift.
                let (now_t, audio_clock) = self.clock(Instant::now());
                let drop_before = audio_clock.then_some(now_t);
                let next = self.source.as_mut().map(|s| s.next(drop_before));
                match next {
                    Some(Ok(Some(frame))) => self.pending = Some(frame),
                    Some(Ok(None)) | None => {
                        self.playing = false;
                        self.audio.set_playing(false);
                        self.report_position();
                        continue;
                    }
                    Some(Err(e)) => {
                        self.playing = false;
                        self.audio.set_playing(false);
                        self.report_position();
                        self.error(format!("decode failed: {e}"));
                        continue;
                    }
                }
            }
            let Some(frame) = self.pending.clone() else { continue };

            let now = Instant::now();
            let (now_t, audio_clock) = self.clock(now);
            let lead = frame.pts - now_t;
            if lead > 0.0 || !self.backlog.is_empty() {
                let mut wait = Duration::from_secs_f64(lead.max(0.0));
                if audio_clock {
                    // The audio clock can stall (underrun) or jump, so look
                    // again soon rather than sleeping the whole lead.
                    wait = wait.min(AUDIO_CLOCK_POLL);
                }
                match self.next_cmd(&rx, Some(wait)) {
                    Ok(Some(cmd)) => {
                        self.handle(cmd, &rx);
                        continue;
                    }
                    Ok(None) if audio_clock => continue,
                    Ok(None) => {}
                    Err(()) => return,
                }
            } else if !audio_clock && lead < -0.25 {
                // Fell badly behind (e.g. the machine stalled): re-anchor
                // rather than fast-forwarding through a burst of frames.
                self.anchor = (now, frame.pts);
            }
            self.pending = None;
            self.show(frame, false);
        }
    }
}

pub fn run(
    rx: Receiver<PlayerCmd>,
    render: Sender<RenderMsg>,
    slot: Arc<FrameSlot>,
    generation: Arc<AtomicU64>,
    volume: Arc<Volume>,
    app: AppHandle,
) {
    if let Err(e) = decode::init() {
        eprintln!("[preview] ffmpeg init failed: {e}");
        return;
    }
    let mut player = Player {
        app,
        render,
        slot,
        generation,
        source: None,
        audio: Audio::start(volume),
        playing: false,
        anchor: (Instant::now(), 0.0),
        pending: None,
        shown: None,
        last_position_event: Instant::now(),
        backlog: VecDeque::new(),
    };
    // Dev hook: open a file at startup.
    if let Ok(path) = std::env::var("MONTAGUE_PREVIEW_OPEN") {
        // Give the render thread a moment to come up and size the surface.
        std::thread::sleep(Duration::from_millis(1500));
        player.handle(PlayerCmd::Open(path.into()), &rx);
    }
    player.run(rx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn player() -> Player<tauri::test::MockRuntime> {
        let app = tauri::test::mock_app();
        let (render, _) = mpsc::channel();
        Player {
            app: app.handle().clone(),
            render,
            slot: Arc::default(),
            generation: Arc::default(),
            source: None,
            audio: Audio::disabled(),
            playing: false,
            anchor: (Instant::now(), 0.0),
            pending: None,
            shown: None,
            last_position_event: Instant::now(),
            backlog: VecDeque::new(),
        }
    }

    #[test]
    fn pause_is_handled_before_an_overdue_frame() {
        let mut player = player();
        player.playing = true;
        player.anchor = (Instant::now() - Duration::from_secs(10), 0.0);
        player.pending = Some(Arc::new(VideoFrame {
            planes: std::array::from_fn(|_| super::super::Plane {
                data: vec![0], stride: 1, width: 1, height: 1,
            }),
            pts: 0.0,
            display_aspect: 1.0,
            matrix: 0,
            full_range: false,
        }));
        let slot = player.slot.clone();
        let (tx, rx) = mpsc::channel();
        tx.send(PlayerCmd::Pause).unwrap();
        drop(tx);
        player.run(rx);
        assert!(slot.take().is_none(), "queued Pause must precede presentation");
    }

    #[test]
    fn failed_open_preserves_playback_state() {
        let mut player = player();
        player.playing = true;
        player.shown = Some(1.5);
        let (_tx, rx) = mpsc::channel();
        player.handle(PlayerCmd::Open(PathBuf::from("/nonexistent/montague-test.mp4")), &rx);
        assert!(player.playing);
        assert_eq!(player.shown, Some(1.5));
    }
}
