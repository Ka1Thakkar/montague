//! Player thread: owns the decoder and the playback clock, and hands decoded
//! frames to the render thread through a latest-frame mailbox.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter};

use super::decode::{self, Decoded, Media, SeekResult};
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
}

/// During playback the UI hears about the position at most this often; seeks,
/// play, pause and end of stream are always reported straight away.
const POSITION_INTERVAL: Duration = Duration::from_millis(66);

struct Player<R: tauri::Runtime> {
    app: AppHandle<R>,
    render: Sender<RenderMsg>,
    slot: Arc<FrameSlot>,
    /// Bumped by the command sender for every command, so a long seek can
    /// notice it has been superseded.
    generation: Arc<AtomicU64>,
    media: Option<Media>,
    playing: bool,
    /// Wall-clock instant and media time that playback is anchored to.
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

    fn convert(&mut self, decoded: &Decoded) -> Option<Arc<VideoFrame>> {
        let media = self.media.as_mut()?;
        match media.to_video_frame(decoded) {
            Ok(f) => Some(Arc::new(f)),
            Err(e) => {
                self.error(format!("convert failed: {e}"));
                None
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
                match Media::open(&path) {
                    Ok((media, info)) => {
                        self.playing = false;
                        self.pending = None;
                        self.shown = None;
                        self.media = Some(media);
                        let _ = self.app.emit("preview://loaded", info);
                        self.seek_to(0.0);
                    }
                    Err(e) => {
                        // Keep the current clip and playback state intact if
                        // its replacement cannot be opened.
                        self.error(format!("could not open {}: {e}", path.display()));
                    }
                }
            }
            PlayerCmd::Play => {
                if self.media.is_some() && !self.playing {
                    self.playing = true;
                    self.anchor = (Instant::now(), self.shown.unwrap_or(0.0));
                    self.report_position();
                }
            }
            PlayerCmd::Pause => {
                // Keep any pending (decoded, not yet shown) frame so resuming
                // continues without skipping it.
                if self.playing {
                    self.playing = false;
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
                self.seek_to(t);
            }
        }
    }

    fn seek_to(&mut self, t: f64) {
        let Some(media) = self.media.as_mut() else { return };
        // Already showing the frame for `t` (e.g. a repeated scrub event).
        let frame = media.frame_duration();
        if self.pending.is_none() && self.shown.is_some_and(|s| t + frame * 0.01 >= s && t < s + frame * 0.99) {
            self.report_position();
            return;
        }
        self.pending = None;
        let start = Instant::now();
        let generation = self.generation.load(Ordering::Acquire);
        let cancelled = || self.generation.load(Ordering::Acquire) != generation;
        let result = media.seek_cancellable(t, &cancelled);
        let (decoded, exact, frames) = match result {
            Ok((SeekResult::Exact(d), n)) => (d, true, n),
            Ok((SeekResult::Approximate(d), n)) => (d, false, n),
            Ok((SeekResult::Nothing, _)) => return,
            Err(e) => return self.error(format!("seek failed: {e}")),
        };
        if let Some(vf) = self.convert(&decoded) {
            let ms = start.elapsed().as_secs_f64() * 1000.0;
            let _ = self.app.emit("preview://seek", SeekTiming { target: t, ms, decoded_frames: frames, exact });
            self.show(vf, true);
            self.anchor = (Instant::now(), self.shown.unwrap_or(t));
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
                let next = self.media.as_mut().map(|m| m.next_frame());
                match next {
                    Some(Ok(Some(decoded))) => self.pending = self.convert(&decoded),
                    Some(Ok(None)) | None => {
                        self.playing = false;
                        self.report_position();
                        continue;
                    }
                    Some(Err(e)) => {
                        self.playing = false;
                        self.report_position();
                        self.error(format!("decode failed: {e}"));
                        continue;
                    }
                }
            }
            let Some(frame) = self.pending.clone() else { continue };

            let (anchor_at, anchor_t) = self.anchor;
            let due = anchor_at + Duration::from_secs_f64((frame.pts - anchor_t).max(0.0));
            let now = Instant::now();
            if due > now || !self.backlog.is_empty() {
                match self.next_cmd(&rx, Some(due.saturating_duration_since(now))) {
                    Ok(Some(cmd)) => {
                        self.handle(cmd, &rx);
                        continue;
                    }
                    Ok(None) => {}
                    Err(()) => return,
                }
            } else if now - due > Duration::from_millis(250) {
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
        media: None,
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
            media: None,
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
