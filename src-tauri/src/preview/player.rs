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
use super::{FrameSlot, Heard, Picture, RenderMsg, Trying};
use crate::project::{ClipId, Project};

pub enum PlayerCmd {
    /// The project to play from now on, playing on if it was: from timeline time `at` when given; otherwise
    /// from where the playhead is.
    SetProject { project: Arc<Project>, at: Option<f64> },
    Play,
    /// Plays at this speed: 2 is twice as fast, -1 backwards. Sound plays
    /// forwards up to [`MAX_SOUND_RATE`]. 1 is the same as
    /// [`PlayerCmd::Play`].
    Shuttle(f64),
    /// How fast [`PlayerCmd::Play`] plays.
    SetSpeed(f64),
    Pause,
    Seek(f64),
    /// Loops playback over `[start, end)` timeline seconds, or stops looping.
    SetLoop(Option<(f64, f64)>),
    /// Decodes the files this picks, such as proxies, instead of the media
    /// files. Sent again when a proxy becomes ready.
    SetMediaPaths(Option<MediaPaths>),
    /// Draws a clip as if it were placed like this, until the project next
    /// changes; `None` goes back to how it is.
    Try(Option<(ClipId, Trying)>),
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Position {
    time: f64,
    playing: bool,
    /// Playback speed: 1 normally, negative backwards.
    rate: f64,
}

/// The fastest shuttle speed, either way.
pub const MAX_RATE: f64 = 8.0;

/// The fastest speed with sound: past this, speech can't be followed.
pub const MAX_SOUND_RATE: f64 = 2.0;

/// The meters hear about the sound's level this often while it plays.
const LEVELS_INTERVAL: Duration = Duration::from_millis(33);

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct SeekTiming {
    target: f64,
    ms: f64,
    decoded_frames: u32,
    exact: bool,
    cached: bool,
}

/// A paused frame from a proxy is redrawn from the original after this long
/// without another command, so scrubbing and stepping stay on the proxy.
const UPGRADE_AFTER: Duration = Duration::from_millis(150);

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
    heard: Arc<Heard>,
    playing: bool,
    /// Playback speed while playing: 1 normally, negative backwards.
    rate: f64,
    /// The speed Play plays at.
    speed: f64,
    last_levels_event: Instant,
    /// Wall-clock instant and media time that playback is anchored to, when
    /// there is no audio clock.
    anchor: (Instant, f64),
    /// Decoded and converted, waiting for its timeline time.
    pending: Option<(Arc<Picture>, f64)>,
    shown: Option<f64>,
    /// Where the playhead is meant to be: the frame on screen, or where the
    /// last seek was going if it was cut short.
    wanted: f64,
    /// While looping: the timeline time at which to go back to the range's
    /// start (when the frame past its end would have been shown).
    loop_due: Option<f64>,
    last_position_event: Instant,
    /// Commands taken off the channel but not handled yet, in order.
    backlog: VecDeque<PlayerCmd>,
    /// Playback goes back to the start of this range on reaching its end.
    looping: Option<(f64, f64)>,
    paths: Option<MediaPaths>,
    /// Timeline time of a frame on screen that came from a proxy, to redraw
    /// from the original once paused and idle.
    upgrade: Option<f64>,
    /// Decodes the original files for those redraws. Kept only while
    /// paused, as its frame caches are large.
    originals: Option<TimelineVideo>,
    /// What is being tried on a clip, until the project changes.
    tried: Option<(ClipId, Trying)>,
}

impl<R: tauri::Runtime> Player<R> {
    fn show(&mut self, picture: Arc<Picture>, time: f64, report: bool) {
        self.shown = Some(time);
        self.wanted = time;
        self.upgrade = self.video.as_ref().is_some_and(|v| v.substituted_at(time)).then_some(time);
        self.slot.put(picture);
        let _ = self.render.send(RenderMsg::FrameReady);
        if report || self.last_position_event.elapsed() >= POSITION_INTERVAL {
            self.report_position();
        }
        if self.playing && self.rate == 1.0 {
            let now = Instant::now();
            let time = self.audio.clock(now).unwrap_or_else(|| self.anchor.1 + now.saturating_duration_since(self.anchor.0).as_secs_f64());
            self.heard.set(now, time);
        }
        if self.playing && self.last_levels_event.elapsed() >= LEVELS_INTERVAL {
            self.last_levels_event = Instant::now();
            if let Some(peaks) = self.audio.take_peaks() {
                let _ = self.app.emit("preview://levels", peaks);
            }
        }
    }

    fn report_position(&mut self) {
        self.last_position_event = Instant::now();
        let time = self.at();
        let _ = self.app.emit("preview://position", Position { time, playing: self.playing, rate: self.rate });
    }

    /// Media time playback has reached: the audio clock while audio plays,
    /// else the wall clock from the anchor, at the playback speed.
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
                (t + now.saturating_duration_since(at).as_secs_f64() * self.rate, false)
            }
        }
    }

    /// Stops playing, back at normal speed, and says so.
    fn stop(&mut self) {
        let silent = !self.audible();
        self.playing = false;
        self.rate = 1.0;
        self.audio.set_playing(false);
        if silent {
            // The sound stayed where it was; bring it to the picture.
            self.audio.seek(self.at());
        }
        self.report_position();
    }

    /// Whether sound plays at the current speed.
    fn audible(&self) -> bool {
        self.rate > 0.0 && self.rate <= MAX_SOUND_RATE
    }

    /// Plays from here at `rate`, whether or not it was playing.
    fn play_at(&mut self, rate: f64) {
        // The decoder carries on from the frame on screen, so a frame
        // decoded ahead is only no use when the direction changes.
        if rate < 0.0 || self.rate < 0.0 {
            self.pending = None;
        }
        let t = self.at();
        if self.playing {
            self.audio.set_playing(false);
            self.audio.seek(t);
        }
        self.playing = true;
        self.rate = rate;
        self.originals = None;
        self.anchor = (Instant::now(), t);
        if self.audible() {
            self.audio.play_from(t, rate);
        }
        self.report_position();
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

    /// The playhead: the frame on screen, or where it was meant to go.
    fn at(&self) -> f64 {
        self.shown.unwrap_or(self.wanted)
    }

    fn handle(&mut self, cmd: PlayerCmd, rx: &Receiver<PlayerCmd>) {
        // Any command can move or stop playback; a loop still due is worked
        // out again from where it leaves things.
        self.loop_due = None;
        match cmd {
            PlayerCmd::SetProject { mut project, mut at } => {
                // Typing a title or dragging its sliders sends many; only
                // the latest matters.
                self.backlog.extend(rx.try_iter());
                while let Some(PlayerCmd::SetProject { project: next, at: from }) = self.backlog.front() {
                    project = next.clone();
                    at = from.or(at);
                    self.backlog.pop_front();
                }
                self.set_project(project, at)
            }
            PlayerCmd::Shuttle(rate) if rate != 1.0 => {
                if self.video.is_some() && rate != 0.0 {
                    self.play_at(rate.clamp(-MAX_RATE, MAX_RATE));
                }
            }
            PlayerCmd::Play | PlayerCmd::Shuttle(_) => {
                if self.video.is_none() || (self.playing && self.rate == self.speed) {
                    return;
                }
                // Looping from outside the range starts at its start.
                if !self.playing
                    && let Some((start, end)) = self.looping
                    && self.shown.is_none_or(|t| t < start - 1e-6 || t >= end - 1e-6)
                {
                    self.seek_to(start, false);
                }
                self.play_at(self.speed);
            }
            PlayerCmd::SetSpeed(speed) => {
                let was = std::mem::replace(&mut self.speed, speed.clamp(0.25, MAX_SOUND_RATE));
                if self.playing && self.rate == was && self.speed != was {
                    self.play_at(self.speed);
                }
            }
            PlayerCmd::Pause => {
                // Keep any pending (decoded, not yet shown) frame so resuming
                // continues without skipping it.
                if self.playing {
                    self.stop();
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
            PlayerCmd::Try(mut tried) => {
                // Only the latest of a drag's matters.
                self.backlog.extend(rx.try_iter());
                while let Some(PlayerCmd::Try(next)) = self.backlog.front() {
                    tried = next.clone();
                    self.backlog.pop_front();
                }
                if tried == self.tried {
                    return;
                }
                self.tried = tried.clone();
                if let Some(video) = self.video.as_mut() {
                    video.try_on(tried);
                    // Playing, the next frame shows it.
                    if !self.playing {
                        let t = self.at();
                        self.pending = None;
                        self.shown = None;
                        self.seek_to(t, false);
                    }
                }
            }
            PlayerCmd::SetMediaPaths(paths) => {
                self.paths = paths;
                // Reopen the media whose file changed, keeping the rest. The
                // sound doesn't change, so it plays on undisturbed.
                if let Some(video) = self.video.take() {
                    let t = self.at();
                    let mut video = TimelineVideo::reusing(video.project().clone(), Some(video), self.paths.clone());
                    video.try_on(self.tried.clone());
                    self.video = Some(video);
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
            // Seek even when the start is the frame on screen (a range one
            // frame long), so the decoder and sound go back too.
            self.shown = None;
            self.seek_to(start, false);
            if let Some(shown) = self.shown {
                self.anchor = (Instant::now(), shown);
                if self.audible() {
                    self.audio.play_from(shown, self.rate);
                }
            }
        }
    }

    fn set_project(&mut self, project: Arc<Project>, at: Option<f64>) {
        let t = at.unwrap_or_else(|| self.at());
        let audio = self.audio.format().map(|(rate, channels)| {
            Box::new(TimelineAudio::new(project.clone(), rate, channels)) as Box<dyn super::audio::AudioSource>
        });
        self.audio.load(audio, t);
        self.video = Some(TimelineVideo::reusing(project, self.video.take(), self.paths.clone()));
        self.tried = None;
        // What was on screen or decoded ahead may have changed.
        self.pending = None;
        self.shown = None;
        self.seek_to(t, false);
        if self.playing {
            let shown = self.shown.unwrap_or(t);
            self.anchor = (Instant::now(), shown);
            if self.audible() {
                self.audio.play_from(shown, self.rate);
            }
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
        self.wanted = t;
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
        self.show(seek.picture, pts, true);
        self.anchor = (Instant::now(), pts);
        // Audio picks up from the frame on screen, so they start together.
        // Going backwards it stays put until normal speed resumes.
        let backwards = self.playing && self.rate < 0.0;
        if scrub {
            self.audio.scrub(pts);
        } else if !backwards {
            self.audio.seek(pts);
        }
    }

    /// At the end of the timeline: shows its last frame, if catching up
    /// with the clock skipped it.
    fn show_last_frame(&mut self) {
        let Some(video) = self.video.as_ref() else { return };
        let (duration, frame) = (video.duration(), video.frame_duration());
        if self.shown.is_some_and(|s| s + frame * 1.01 < duration) {
            self.seek_to(duration - frame * 0.5, false);
        }
    }

    /// Redraws the paused frame from the original file, if it came from a
    /// proxy. Leaves the position as it is; a command arriving meanwhile
    /// cancels it.
    fn upgrade_frame(&mut self) {
        let Some(t) = self.upgrade.take() else { return };
        let Some(video) = self.video.as_ref() else { return };
        if self.playing || self.shown != Some(t) {
            return;
        }
        let project = video.project().clone();
        let mut originals = match self.originals.take() {
            Some(o) if Arc::ptr_eq(o.project(), &project) => o,
            previous => TimelineVideo::reusing(project, previous, None),
        };
        let generation = self.generation.load(Ordering::Acquire);
        let cancelled = || self.generation.load(Ordering::Acquire) != generation;
        originals.try_on(self.tried.clone());
        match originals.seek(t, &cancelled) {
            Ok(Some(shown)) if !cancelled() => {
                self.slot.put(shown.picture);
                let _ = self.render.send(RenderMsg::FrameReady);
            }
            Ok(_) => {}
            Err(e) => self.error(format!("decoding the original failed: {e}")),
        }
        self.originals = Some(originals);
    }

    /// One step of playing backwards: show the frame the clock has come
    /// back to, then wait until the one before it is due. Stops at the
    /// start. Errs when the command channel has closed.
    fn reverse_tick(&mut self, rx: &Receiver<PlayerCmd>) -> Result<(), ()> {
        let (t, _) = self.clock(Instant::now());
        // Seeking re-anchors the clock to the frame it lands on; keep the
        // shuttle's own anchor so time spent decoding isn't lost.
        let anchor = self.anchor;
        self.seek_to(t.max(0.0), false);
        self.anchor = anchor;
        let Some(shown) = self.shown else {
            self.stop();
            return Ok(());
        };
        if t <= 0.0 {
            self.stop();
            return Ok(());
        }
        // The frame before this one is due when the clock passes this
        // frame's start.
        let wait = Duration::from_secs_f64(((t - shown) / -self.rate).max(0.001));
        match self.next_cmd(rx, Some(wait)) {
            Ok(Some(cmd)) => self.handle(cmd, rx),
            Ok(None) => {}
            Err(()) => return Err(()),
        }
        Ok(())
    }

    fn run(mut self, rx: Receiver<PlayerCmd>) {
        loop {
            // Check commands even when decoding is slower than real time and
            // every frame is already overdue. Otherwise Pause/Open/Seek can
            // sit unread until EOF.
            let wait = if self.playing {
                Some(Duration::ZERO)
            } else {
                self.upgrade.map(|_| UPGRADE_AFTER)
            };
            match self.next_cmd(&rx, wait) {
                Ok(Some(cmd)) => {
                    self.handle(cmd, &rx);
                    continue;
                }
                Ok(None) if !self.playing => {
                    self.upgrade_frame();
                    continue;
                }
                Ok(None) => {}
                Err(()) => return,
            }

            if self.rate < 0.0 {
                if self.reverse_tick(&rx).is_err() {
                    return;
                }
                continue;
            }

            if self.pending.is_none() && self.loop_due.is_none() {
                // Behind the clock (audio, or a fast shuttle): skip frames
                // rather than drift.
                let (now_t, audio_clock) = self.clock(Instant::now());
                let drop_before = (audio_clock || self.rate > 1.0).then_some(now_t);
                let next = self.video.as_mut().map(|v| v.next(drop_before));
                match next {
                    // Past the loop's end: go back when that frame is due,
                    // not straight away, so a short range still takes its
                    // time.
                    Some(Ok(Some(shown))) if self.loops_back(shown.time) => self.loop_due = Some(shown.time),
                    Some(Ok(Some(shown))) => self.pending = Some((shown.picture, shown.time)),
                    Some(Ok(None)) if self.looping.is_some() && self.shown.is_some() => {
                        self.loop_due = Some(self.video.as_ref().map_or(0.0, TimelineVideo::duration));
                    }
                    Some(Ok(None)) | None => {
                        self.show_last_frame();
                        self.stop();
                        continue;
                    }
                    Some(Err(e)) => {
                        self.stop();
                        self.error(format!("decode failed: {e}"));
                        continue;
                    }
                }
            }
            let (frame, time) = match (self.pending.clone(), self.loop_due) {
                (Some((frame, time)), _) => (Some(frame), time),
                (None, Some(time)) => (None, time),
                (None, None) => continue,
            };

            let now = Instant::now();
            let (now_t, audio_clock) = self.clock(now);
            let lead = time - now_t;
            if lead > 0.0 || !self.backlog.is_empty() {
                // Lead is media time; at 4× it passes four times as fast.
                let mut wait = Duration::from_secs_f64(lead.max(0.0) / self.rate);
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
            } else if !audio_clock && lead < -0.25 * self.rate {
                // Fell badly behind (e.g. the machine stalled): re-anchor
                // rather than fast-forwarding through a burst of frames.
                self.anchor = (now, time);
            }
            self.pending = None;
            match frame {
                Some(frame) => self.show(frame, time, false),
                None => {
                    self.loop_due = None;
                    self.loop_back();
                }
            }
        }
    }
}

pub fn run(
    rx: Receiver<PlayerCmd>,
    render: Sender<RenderMsg>,
    slot: Arc<FrameSlot>,
    generation: Arc<AtomicU64>,
    volume: Arc<Volume>,
    heard: Arc<Heard>,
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
        heard,
        playing: false,
        rate: 1.0,
        speed: 1.0,
        last_levels_event: Instant::now(),
        anchor: (Instant::now(), 0.0),
        pending: None,
        shown: None,
        wanted: 0.0,
        loop_due: None,
        last_position_event: Instant::now(),
        backlog: VecDeque::new(),
        looping: None,
        paths: None,
        upgrade: None,
        originals: None,
        tried: None,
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
            heard: Arc::default(),
            playing: false,
            rate: 1.0,
            speed: 1.0,
            last_levels_event: Instant::now(),
            anchor: (Instant::now(), 0.0),
            pending: None,
            shown: None,
            wanted: 0.0,
            loop_due: None,
            last_position_event: Instant::now(),
            backlog: VecDeque::new(),
            looping: None,
            paths: None,
            upgrade: None,
            originals: None,
            tried: None,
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
        player.pending = Some((Arc::new(Picture { layers: Vec::new(), aspect: 1.0 }), 0.0));
        let slot = player.slot.clone();
        let (tx, rx) = mpsc::channel();
        tx.send(PlayerCmd::Pause).unwrap();
        drop(tx);
        player.run(rx);
        assert!(slot.take().is_none(), "queued Pause must precede presentation");
    }

    /// A paused proxy frame is redrawn from the original, without moving.
    #[test]
    fn a_paused_proxy_frame_upgrades_to_the_original() {
        use crate::project::{Clip, ClipId, Op, Project, Time, TrackKind, edit};
        use std::path::Path;
        use std::process::Command;

        if !Command::new("ffmpeg").arg("-version").output().is_ok_and(|o| o.status.success()) {
            return;
        }
        decode::init().unwrap();
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join(format!("player-tests-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let original = dir.join("original.mp4");
        let status = Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc=size=1280x720:rate=25", "-t", "1"])
            .args(["-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p"])
            .arg(&original)
            .status()
            .unwrap();
        assert!(status.success());
        let proxy = dir.join("proxy.mp4");
        crate::proxy::make(&original, &proxy, &mut |_| true).unwrap();

        let mut p = Project::default();
        let op = edit::add_media(&p, original.clone(), Time::from_secs_f64(1.0), true, false);
        let Op::AddMedia { media: ref m } = op else { unreachable!() };
        let media = m.id;
        p.apply(op).unwrap();
        let op = edit::add_track(&p, TrackKind::Video, "V1", 0);
        let Op::AddTrack { track: ref t, .. } = op else { unreachable!() };
        let track = t.id;
        p.apply(op).unwrap();
        let clip = Clip { id: ClipId(p.new_id()), media, start: Time::ZERO, source_in: Time::ZERO, duration: Time::from_secs_f64(1.0), sound: false, level: Default::default(), placement: Default::default(), grade: Default::default(), cut_out: None, zooms: Vec::new(), mount: None, cursor: Default::default(), title: None, card: None, scene: None, enter: None, exit: None, speed: Default::default(), keys: Default::default(), spoken: None, cue: None };
        p.apply(Op::AddClip { track, clip }).unwrap();

        let mut player = player();
        let (_tx, rx) = mpsc::channel();
        let wanted = original.clone();
        let paths: MediaPaths = Arc::new(move |p: &Path| (p == wanted).then(|| proxy.clone()));
        player.handle(PlayerCmd::SetMediaPaths(Some(paths)), &rx);
        player.handle(PlayerCmd::SetProject { project: Arc::new(p.clone()), at: None }, &rx);
        player.handle(PlayerCmd::Seek(0.4), &rx);
        let width = |player: &Player<_>| player.slot.take().and_then(|p| p.top().map(|f| f.planes[0].width));
        assert_eq!(width(&player), Some(960));
        assert_eq!(player.upgrade, Some(0.4));

        player.upgrade_frame();
        assert_eq!(width(&player), Some(1280));
        assert_eq!((player.shown, player.upgrade), (Some(0.4), None));

        // Without proxies there is nothing to upgrade.
        player.handle(PlayerCmd::SetMediaPaths(None), &rx);
        assert_eq!(width(&player), Some(1280));
        assert_eq!(player.upgrade, None);

        // Another version of the project, from a time of its own: playback
        // carries on from there.
        player.handle(PlayerCmd::Play, &rx);
        let cut = edit::ripple_delete(&p, Time::ZERO, Time::from_secs_f64(0.2)).unwrap();
        p.apply_all(cut).unwrap();
        player.handle(PlayerCmd::SetProject { project: Arc::new(p), at: Some(0.2) }, &rx);
        assert_eq!((player.shown, player.playing), (Some(0.2), true));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A loop one frame long goes back once per frame, rather than spinning
    /// or never going back.
    #[test]
    fn a_one_frame_loop_takes_a_frame_each_time() {
        use crate::project::{Clip, ClipId, Op, Project, Time, TrackKind, edit};
        use std::path::Path;
        use std::process::Command;
        use std::sync::atomic::AtomicUsize;
        use tauri::Listener;

        if !Command::new("ffmpeg").arg("-version").output().is_ok_and(|o| o.status.success()) {
            return;
        }
        decode::init().unwrap();
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join(format!("player-loop-tests-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let clip_path = dir.join("clip.mp4");
        let status = Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc=size=160x120:rate=25", "-t", "1"])
            .args(["-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p"])
            .arg(&clip_path)
            .status()
            .unwrap();
        assert!(status.success());
        let mut p = Project::default();
        p.apply(Op::SetSettings { settings: crate::project::Settings { rate: crate::project::Rate { num: 25, den: 1 }, ..Default::default() } }).unwrap();
        let op = edit::add_media(&p, clip_path, Time::from_secs_f64(1.0), true, false);
        let Op::AddMedia { media: ref m } = op else { unreachable!() };
        let media = m.id;
        p.apply(op).unwrap();
        let op = edit::add_track(&p, TrackKind::Video, "V1", 0);
        let Op::AddTrack { track: ref t, .. } = op else { unreachable!() };
        let track = t.id;
        p.apply(op).unwrap();
        let clip = Clip { id: ClipId(p.new_id()), media, start: Time::ZERO, source_in: Time::ZERO, duration: Time::from_secs_f64(1.0), sound: false, level: Default::default(), placement: Default::default(), grade: Default::default(), cut_out: None, zooms: Vec::new(), mount: None, cursor: Default::default(), title: None, card: None, scene: None, enter: None, exit: None, speed: Default::default(), keys: Default::default(), spoken: None, cue: None };
        p.apply(Op::AddClip { track, clip }).unwrap();

        let mut player = player();
        let seeks = Arc::new(AtomicUsize::new(0));
        let counter = seeks.clone();
        player.app.listen_any("preview://seek", move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
        });
        let (tx, rx) = mpsc::channel();
        player.handle(PlayerCmd::SetProject { project: Arc::new(p), at: None }, &rx);
        player.handle(PlayerCmd::SetLoop(Some((0.4, 0.44))), &rx);
        player.handle(PlayerCmd::Seek(0.4), &rx);
        let before = seeks.load(Ordering::SeqCst);
        let driver = std::thread::spawn(move || {
            tx.send(PlayerCmd::Play).unwrap();
            std::thread::sleep(Duration::from_millis(1000));
            tx.send(PlayerCmd::Pause).unwrap();
        });
        player.run(rx);
        driver.join().unwrap();
        // About 25 frames' time: about 25 trips back to the start. A stalled
        // loop makes one or none; a slow machine (a debug build on CI) fewer
        // than 25 but still several.
        let loops = seeks.load(Ordering::SeqCst) - before;
        assert!((5..=50).contains(&loops), "{loops} loops in 1 s");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every position a player reported, as (time, playing, rate).
    type Positions = Arc<std::sync::Mutex<Vec<(f64, bool, f64)>>>;

    /// A one-second, 25 fps clip on a timeline, and a player for it that
    /// records every position it reports.
    fn shuttle_player(name: &str) -> Option<(Player<tauri::test::MockRuntime>, Positions)> {
        use crate::project::{Clip, ClipId, Op, Project, Time, TrackKind, edit};
        use std::path::Path;
        use std::process::Command;
        use tauri::Listener;

        if !Command::new("ffmpeg").arg("-version").output().is_ok_and(|o| o.status.success()) {
            return None;
        }
        decode::init().unwrap();
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join(format!("player-shuttle-tests-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let clip_path = dir.join(format!("{name}.mp4"));
        let status = Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc=size=160x120:rate=25", "-t", "1"])
            .args(["-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p"])
            .arg(&clip_path)
            .status()
            .unwrap();
        assert!(status.success());
        let mut p = Project::default();
        p.apply(Op::SetSettings { settings: crate::project::Settings { rate: crate::project::Rate { num: 25, den: 1 }, ..Default::default() } }).unwrap();
        let op = edit::add_media(&p, clip_path, Time::from_secs_f64(1.0), true, false);
        let Op::AddMedia { media: ref m } = op else { unreachable!() };
        let media = m.id;
        p.apply(op).unwrap();
        let op = edit::add_track(&p, TrackKind::Video, "V1", 0);
        let Op::AddTrack { track: ref t, .. } = op else { unreachable!() };
        let track = t.id;
        p.apply(op).unwrap();
        let clip = Clip { id: ClipId(p.new_id()), media, start: Time::ZERO, source_in: Time::ZERO, duration: Time::from_secs_f64(1.0), sound: false, level: Default::default(), placement: Default::default(), grade: Default::default(), cut_out: None, zooms: Vec::new(), mount: None, cursor: Default::default(), title: None, card: None, scene: None, enter: None, exit: None, speed: Default::default(), keys: Default::default(), spoken: None, cue: None };
        p.apply(Op::AddClip { track, clip }).unwrap();

        let mut player = player();
        let (_tx, rx) = mpsc::channel();
        player.handle(PlayerCmd::SetProject { project: Arc::new(p), at: None }, &rx);
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let record = seen.clone();
        player.app.listen_any("preview://position", move |e| {
            let v: serde_json::Value = serde_json::from_str(e.payload()).unwrap();
            record.lock().unwrap().push((v["time"].as_f64().unwrap(), v["playing"].as_bool().unwrap(), v["rate"].as_f64().unwrap()));
        });
        Some((player, seen))
    }

    /// Runs the player while `script` sends it commands.
    fn drive(player: Player<tauri::test::MockRuntime>, script: impl FnOnce(&mpsc::Sender<PlayerCmd>) + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        let driver = std::thread::spawn(move || script(&tx));
        player.run(rx);
        driver.join().unwrap();
    }

    #[test]
    fn shuttling_backwards_goes_back_in_time_and_stops_at_the_start() {
        let Some((mut player, seen)) = shuttle_player("back") else { return };
        let (_tx, rx) = mpsc::channel();
        player.handle(PlayerCmd::Seek(0.9), &rx);
        seen.lock().unwrap().clear();
        // Sleeps can run long on a busy machine: time what really passed.
        let elapsed = Arc::new(std::sync::Mutex::new(0.0));
        let took = elapsed.clone();
        drive(player, move |tx| {
            let start = std::time::Instant::now();
            tx.send(PlayerCmd::Shuttle(-2.0)).unwrap();
            std::thread::sleep(Duration::from_millis(200));
            tx.send(PlayerCmd::Pause).unwrap();
            *took.lock().unwrap() = start.elapsed().as_secs_f64();
            // Then all the way back, fast: it stops by itself at 0.
            tx.send(PlayerCmd::Shuttle(-8.0)).unwrap();
            std::thread::sleep(Duration::from_millis(600));
        });
        let seen = seen.lock().unwrap().clone();
        let paused = seen.iter().position(|&(_, playing, _)| !playing).expect("paused");
        let (going, rest) = seen.split_at(paused);
        assert!(going.iter().all(|&(_, playing, rate)| playing && rate == -2.0), "{going:?}");
        assert!(going.windows(2).all(|w| w[1].0 <= w[0].0), "only backwards: {going:?}");
        // At 2× it goes back twice the time that passed (a slow machine may
        // show a little less); a shuttle that doesn't move, runs forwards or
        // runs too fast fails.
        let (at_pause, elapsed) = (rest[0].0, *elapsed.lock().unwrap());
        let back = 0.9 - at_pause;
        assert!(back >= 0.1 && back <= 2.0 * elapsed + 0.1, "went back {back:.2} s in {elapsed:.3} s at -2×");
        assert_eq!(rest[0].2, 1.0, "pausing goes back to normal speed");
        let &(end, playing, rate) = seen.last().unwrap();
        assert_eq!((end, playing, rate), (0.0, false, 1.0), "stopped at the start: {seen:?}");
    }

    #[test]
    fn shuttling_forwards_runs_faster_and_back_to_normal() {
        let Some((player, seen)) = shuttle_player("forward") else { return };
        let elapsed = Arc::new(std::sync::Mutex::new(0.0));
        let took = elapsed.clone();
        drive(player, move |tx| {
            let start = std::time::Instant::now();
            tx.send(PlayerCmd::Shuttle(4.0)).unwrap();
            std::thread::sleep(Duration::from_millis(100));
            tx.send(PlayerCmd::Play).unwrap();
            *took.lock().unwrap() = start.elapsed().as_secs_f64();
            std::thread::sleep(Duration::from_millis(100));
            tx.send(PlayerCmd::Shuttle(4.0)).unwrap();
            // The rest of the second at 4× takes under 200 ms.
            std::thread::sleep(Duration::from_millis(500));
        });
        let seen = seen.lock().unwrap().clone();
        let normal = seen.iter().position(|&(_, _, rate)| rate == 1.0).expect("back to normal speed");
        // Where the switch back found it: reported at once, unlike the
        // positions during playback, which come at most every 66 ms.
        let fast = seen[normal].0;
        // At 4× it goes four times the time that passed: well past what
        // normal speed would reach, and not more than 4× allows.
        let elapsed = *elapsed.lock().unwrap();
        assert!(fast >= 2.0 * elapsed.min(0.1) && fast <= 4.0 * elapsed + 0.1, "{fast} s after {elapsed:.3} s at 4×: {seen:?}");
        assert!(seen.windows(2).all(|w| w[1].0 >= w[0].0), "only forwards: {seen:?}");
        let &(end, playing, rate) = seen.last().unwrap();
        assert!(!playing && rate == 1.0 && end > 0.9, "stopped at the end: {seen:?}");
    }

    #[test]
    fn play_uses_the_review_speed_and_follows_changes_to_it() {
        let Some((mut player, seen)) = shuttle_player("speed") else { return };
        let (_tx, rx) = mpsc::channel();
        player.handle(PlayerCmd::SetSpeed(2.0), &rx);
        assert!(!player.playing, "setting it doesn't start playback");
        player.handle(PlayerCmd::Play, &rx);
        assert_eq!((player.playing, player.rate), (true, 2.0));
        player.handle(PlayerCmd::SetSpeed(1.5), &rx);
        assert_eq!(player.rate, 1.5);
        // A shuttle underway is left alone, and Play ends it.
        player.handle(PlayerCmd::Shuttle(4.0), &rx);
        player.handle(PlayerCmd::SetSpeed(1.0), &rx);
        assert_eq!(player.rate, 4.0);
        player.handle(PlayerCmd::Play, &rx);
        assert_eq!(player.rate, 1.0);
        assert!(seen.lock().unwrap().iter().all(|&(t, _, _)| t == 0.0));
    }

    #[test]
    fn falling_behind_near_the_end_still_ends_on_the_last_frame() {
        let Some((mut player, seen)) = shuttle_player("late") else { return };
        let (_tx, rx) = mpsc::channel();
        player.handle(PlayerCmd::Shuttle(4.0), &rx);
        // As if the machine stalled for longer than what's left takes.
        player.anchor.0 -= Duration::from_secs(1);
        drive(player, |_| std::thread::sleep(Duration::from_millis(500)));
        let seen = seen.lock().unwrap().clone();
        let &(end, playing, rate) = seen.last().unwrap();
        assert!((end - 0.96).abs() < 1e-6 && !playing && rate == 1.0, "{seen:?}");
    }
}
