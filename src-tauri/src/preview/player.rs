//! Player thread: plays a project's timeline. Owns the timeline decoders and
//! the playback clock, and hands frames to the render thread through a
//! latest-frame mailbox. When there is audio output, its position is the
//! clock; otherwise the wall clock is. Times here are timeline seconds.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter};

use super::audio::{Audio, Volume};
use super::decode;
use super::timeline_audio::TimelineAudio;
use super::timeline_video::{MediaPaths, TimelineVideo};
use super::{FrameSlot, RenderMsg, VideoFrame};
use crate::project::Project;

pub enum PlayerCmd {
    /// Plays this version of the project from now on, keeping the playhead
    /// where it is (within the new length) and playing on if it was.
    SetProject(Arc<Project>),
    Play,
    Pause,
    Seek(f64),
    /// Loops playback over `[start, end)` timeline seconds, or stops looping.
    SetLoop(Option<(f64, f64)>),
    /// Decodes the files this picks, such as proxies, instead of the media
    /// files. Sent again when a proxy becomes ready.
    SetMediaPaths(Option<MediaPaths>),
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
    video: Option<TimelineVideo>,
    audio: Audio,
    playing: bool,
    /// Wall-clock instant and media time that playback is anchored to, when
    /// there is no audio clock.
    anchor: (Instant, f64),
    /// Decoded and converted, waiting for its timeline time.
    pending: Option<(Arc<VideoFrame>, f64)>,
    shown: Option<f64>,
    last_position_event: Instant,
    /// Commands taken off the channel but not handled yet, in order.
    backlog: VecDeque<PlayerCmd>,
    /// Playback goes back to the start of this range on reaching its end.
    looping: Option<(f64, f64)>,
    paths: Option<MediaPaths>,
}

impl<R: tauri::Runtime> Player<R> {
    fn show(&mut self, frame: Arc<VideoFrame>, time: f64, report: bool) {
        self.shown = Some(time);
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
            PlayerCmd::SetProject(project) => self.set_project(project),
            PlayerCmd::Play => {
                if self.video.is_some() && !self.playing {
                    // Looping from outside the range starts at its start.
                    if let Some((start, end)) = self.looping
                        && self.shown.is_none_or(|t| t < start - 1e-6 || t >= end - 1e-6)
                    {
                        self.seek_to(start, false);
                    }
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
            PlayerCmd::SetLoop(range) => {
                self.looping = range.filter(|(start, end)| end > start);
            }
            PlayerCmd::SetMediaPaths(paths) => {
                self.paths = paths;
                // Reopen the media whose file changed, keeping the rest. The
                // sound doesn't change, so it plays on undisturbed.
                if let Some(video) = self.video.take() {
                    let t = self.shown.unwrap_or(0.0);
                    self.video = Some(TimelineVideo::reusing(video.project().clone(), Some(video), self.paths.clone()));
                    self.pending = None;
                    self.shown = None;
                    self.seek_to(t, false);
                    if self.playing && let Some(shown) = self.shown {
                        self.anchor = (Instant::now(), shown);
                    }
                }
            }
        }
    }

    /// While looping, whether a frame at `time` is past the range's end, so
    /// playback should go back to its start instead.
    fn loops_back(&self, time: f64) -> bool {
        self.looping.is_some_and(|(start, end)| time >= end - 1e-6 && self.shown.is_some_and(|s| s >= start - 1e-6))
    }

    fn loop_back(&mut self) {
        if let Some((start, _)) = self.looping {
            self.pending = None;
            self.seek_to(start, false);
            if let Some(shown) = self.shown {
                self.anchor = (Instant::now(), shown);
                self.audio.play_from(shown);
            }
        }
    }

    fn set_project(&mut self, project: Arc<Project>) {
        let t = self.shown.unwrap_or(0.0);
        let audio = self.audio.format().map(|(rate, channels)| {
            Box::new(TimelineAudio::new(project.clone(), rate, channels)) as Box<dyn super::audio::AudioSource>
        });
        self.audio.load(audio, t);
        self.video = Some(TimelineVideo::reusing(project, self.video.take(), self.paths.clone()));
        // What was on screen or decoded ahead may have changed.
        self.pending = None;
        self.shown = None;
        self.seek_to(t, false);
        if self.playing {
            let shown = self.shown.unwrap_or(t);
            self.anchor = (Instant::now(), shown);
            self.audio.play_from(shown);
        }
    }

    fn seek_to(&mut self, t: f64, scrub: bool) {
        let Some(source) = self.video.as_mut() else { return };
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
        let seek = match source.seek(t, &cancelled) {
            Ok(Some(seek)) => seek,
            Ok(None) => return,
            Err(e) => return self.error(format!("seek failed: {e}")),
        };
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        let _ = self.app.emit(
            "preview://seek",
            SeekTiming { target: t, ms, decoded_frames: seek.decoded, exact: seek.exact, cached: seek.cached },
        );
        let pts = seek.time;
        self.show(seek.frame, pts, true);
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
                let next = self.video.as_mut().map(|v| v.next(drop_before));
                match next {
                    Some(Ok(Some(shown))) if self.loops_back(shown.time) => {
                        self.loop_back();
                        continue;
                    }
                    Some(Ok(Some(shown))) => self.pending = Some((shown.frame, shown.time)),
                    Some(Ok(None)) if self.looping.is_some() && self.shown.is_some() => {
                        self.loop_back();
                        continue;
                    }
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
            let Some((frame, time)) = self.pending.clone() else { continue };

            let now = Instant::now();
            let (now_t, audio_clock) = self.clock(now);
            let lead = time - now_t;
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
                self.anchor = (now, time);
            }
            self.pending = None;
            self.show(frame, time, false);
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
    let player = Player {
        app,
        render,
        slot,
        generation,
        video: None,
        audio: Audio::start(volume),
        playing: false,
        anchor: (Instant::now(), 0.0),
        pending: None,
        shown: None,
        last_position_event: Instant::now(),
        backlog: VecDeque::new(),
        looping: None,
        paths: None,
    };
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
            video: None,
            audio: Audio::disabled(),
            playing: false,
            anchor: (Instant::now(), 0.0),
            pending: None,
            shown: None,
            last_position_event: Instant::now(),
            backlog: VecDeque::new(),
            looping: None,
            paths: None,
        }
    }

    #[test]
    fn playback_loops_back_only_from_inside_the_range() {
        let mut player = player();
        let (_tx, rx) = mpsc::channel();
        player.handle(PlayerCmd::SetLoop(Some((1.0, 1.0))), &rx);
        assert_eq!(player.looping, None, "an empty range doesn't loop");
        player.handle(PlayerCmd::SetLoop(Some((0.5, 1.0))), &rx);
        player.shown = Some(0.9);
        assert!(!player.loops_back(0.95), "still inside the range");
        assert!(player.loops_back(1.0), "the end of the range is outside it");
        // Seeked past the end while playing: back to the start.
        player.shown = Some(3.0);
        assert!(player.loops_back(3.1));
        // Playing up to the range from before it: carry on into it.
        player.shown = Some(0.2);
        assert!(!player.loops_back(1.0));
        player.handle(PlayerCmd::SetLoop(None), &rx);
        player.shown = Some(0.9);
        assert!(!player.loops_back(1.0));
    }

    #[test]
    fn pause_is_handled_before_an_overdue_frame() {
        let mut player = player();
        player.playing = true;
        player.anchor = (Instant::now() - Duration::from_secs(10), 0.0);
        player.pending = Some((Arc::new(VideoFrame {
            planes: std::array::from_fn(|_| super::super::Plane {
                data: vec![0], stride: 1, width: 1, height: 1,
            }),
            pts: 0.0,
            display_aspect: 1.0,
            matrix: 0,
            full_range: false,
        }), 0.0));
        let slot = player.slot.clone();
        let (tx, rx) = mpsc::channel();
        tx.send(PlayerCmd::Pause).unwrap();
        drop(tx);
        player.run(rx);
        assert!(slot.take().is_none(), "queued Pause must precede presentation");
    }
}
