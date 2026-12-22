//! The timeline's picture: for each frame at the project's frame rate, the
//! top video clip at that time, mapped into its media and decoded through
//! that media's [`FrameSource`] (and its frame cache). Gaps are black.
//! Media at a different frame rate is shown frame-on-screen style: each
//! timeline frame shows the media frame covering its time.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};

use super::decode::Error;
use super::frames::{FrameSource, Prepared};
use super::{Plane, VideoFrame};
use crate::project::{Clip, ClipId, MediaId, Project, Rate, Time, TrackKind};

/// Media files kept open at once. Each holds a decoder and a frame cache.
const MAX_OPEN_SOURCES: usize = 4;

/// How far ahead playback looks for the next cut, to open and position the
/// incoming clip's media before it is needed, seconds.
const PREPARE_AHEAD_SECS: f64 = 1.0;

/// Picks the file to decode for a media file, such as its proxy. `None`
/// decodes the file itself.
pub type MediaPaths = Arc<dyn Fn(&Path) -> Option<PathBuf> + Send + Sync>;

/// One timeline frame, ready to show.
pub struct Shown {
    pub frame: Arc<VideoFrame>,
    /// Timeline time, seconds.
    pub time: f64,
    pub exact: bool,
    /// Frames decoded to produce it; 0 when it came from a cache.
    pub decoded: u32,
    pub cached: bool,
    /// The frame starts a clip that was opened and positioned ahead of time.
    pub prepared: bool,
}

struct Current {
    clip: ClipId,
    /// The media frame on screen, and the next one decoded but not yet due.
    frame: Arc<VideoFrame>,
    ahead: Option<Arc<VideoFrame>>,
    ended: bool,
}

pub struct TimelineVideo {
    project: Arc<Project>,
    rate: Rate,
    /// Open media: the source, the file it decodes, and when it was last used.
    sources: HashMap<MediaId, (FrameSource, PathBuf, u64)>,
    paths: Option<MediaPaths>,
    tick: u64,
    current: Option<Current>,
    /// Index of the timeline frame last shown.
    index: Option<i64>,
    black: Arc<VideoFrame>,
    preparer: Preparer,
    /// The cut last asked of the preparer.
    wanted: Option<Cut>,
}

/// A cut coming up in playback: the timeline frame where `clip` takes over,
/// and where in its media that frame is. The whole clip is part of it, so an
/// edit to the clip makes an earlier preparation not match.
#[derive(Clone, Debug, PartialEq)]
struct Cut {
    index: i64,
    clip: Clip,
    path: PathBuf,
    source_time: f64,
}

/// A thread that opens and positions upcoming clips. Only the latest request
/// matters: a newer one cancels the one in progress.
struct Preparer {
    requests: Sender<Cut>,
    latest: Arc<AtomicU64>,
    ready: Arc<Mutex<Option<(Cut, Prepared)>>>,
}

impl Preparer {
    fn new() -> Self {
        let (requests, rx) = mpsc::channel::<Cut>();
        let latest = Arc::new(AtomicU64::new(0));
        let ready = Arc::new(Mutex::new(None));
        let (latest_t, ready_t) = (latest.clone(), ready.clone());
        std::thread::Builder::new()
            .name("montague-prepare".into())
            .spawn(move || {
                // Ends when the TimelineVideo (and its sender) is dropped.
                while let Ok(mut cut) = rx.recv() {
                    while let Ok(newer) = rx.try_recv() {
                        cut = newer;
                    }
                    let mine = latest_t.load(Ordering::Acquire);
                    let cancelled = || latest_t.load(Ordering::Acquire) != mine;
                    if let Ok(Some(p)) = Prepared::open(&cut.path, cut.source_time, &cancelled)
                        && !cancelled()
                    {
                        *ready_t.lock().unwrap_or_else(|e| e.into_inner()) = Some((cut, p));
                    }
                }
            })
            .expect("spawn the clip preparer");
        Self { requests, latest, ready }
    }

    fn request(&self, cut: Cut) {
        self.latest.fetch_add(1, Ordering::AcqRel);
        let _ = self.requests.send(cut);
    }

    /// The prepared media for `cut`, if it is ready.
    fn take(&self, cut: &Cut) -> Option<Prepared> {
        let mut ready = self.ready.lock().unwrap_or_else(|e| e.into_inner());
        if ready.as_ref().is_some_and(|(c, _)| c == cut) { ready.take().map(|(_, p)| p) } else { None }
    }
}

impl TimelineVideo {
    /// Decodes the media files themselves.
    pub fn new(project: Arc<Project>) -> Self {
        Self::reusing(project, None, None)
    }

    /// Plays `project`, decoding the files `paths` picks, and keeping
    /// `previous`'s open media (and their frame caches) that it still uses,
    /// so an edit doesn't re-decode what is on screen.
    pub fn reusing(project: Arc<Project>, previous: Option<TimelineVideo>, paths: Option<MediaPaths>) -> Self {
        let rate = project.settings.rate;
        let aspect = f64::from(project.settings.width) / f64::from(project.settings.height);
        let mut sources = HashMap::new();
        let mut preparer = None;
        if let Some(previous) = previous {
            preparer = Some(previous.preparer);
            for (id, (source, path, used)) in previous.sources {
                let same_file = project.media.get(&id).is_some_and(|m| decode_path(paths.as_ref(), &m.path) == path);
                if same_file {
                    sources.insert(id, (source, path, used));
                }
            }
        }
        Self {
            project,
            rate,
            sources,
            paths,
            tick: 0,
            current: None,
            index: None,
            black: Arc::new(black_frame(aspect)),
            preparer: preparer.unwrap_or_else(Preparer::new),
            wanted: None,
        }
    }

    pub fn project(&self) -> &Arc<Project> {
        &self.project
    }

    pub fn frame_duration(&self) -> f64 {
        self.rate.frame().as_secs_f64()
    }

    pub fn duration(&self) -> f64 {
        self.project.duration().as_secs_f64()
    }

    fn top_clip(&self, t: Time) -> Option<Clip> {
        self.project
            .tracks
            .iter()
            .filter(|tr| tr.kind == TrackKind::Video && !tr.hidden)
            .find_map(|tr| tr.clip_at(t))
            .cloned()
    }

    /// Whether the frame at timeline time `t` (seconds) comes from a file
    /// other than its media file, such as a proxy.
    pub fn substituted_at(&self, t: f64) -> bool {
        let Some(paths) = &self.paths else { return false };
        let t = Time::from_frames(Time::from_secs_f64(t + 1e-6).frames(self.rate), self.rate);
        self.top_clip(t).and_then(|c| self.project.media.get(&c.media)).is_some_and(|m| paths(&m.path).is_some())
    }

    /// Closes the least recently used media (other than the one on screen)
    /// when as many are open as allowed.
    fn make_room(&mut self) {
        if self.sources.len() < MAX_OPEN_SOURCES {
            return;
        }
        let current = self.current.as_ref().and_then(|c| self.project.clip(c.clip).map(|(_, clip)| clip.media));
        let oldest = self
            .sources
            .iter()
            .filter(|(id, _)| Some(**id) != current)
            .min_by_key(|(_, (_, _, used))| *used)
            .map(|(id, _)| *id);
        if let Some(id) = oldest {
            self.sources.remove(&id);
        }
    }

    fn source(&mut self, media: MediaId) -> Result<&mut FrameSource, Error> {
        self.tick += 1;
        if !self.sources.contains_key(&media) {
            self.make_room();
            let original = &self.project.media.get(&media).ok_or(Error::StreamNotFound)?.path;
            let path = decode_path(self.paths.as_ref(), original);
            let (source, _) = FrameSource::open(&path)?;
            self.sources.insert(media, (source, path, 0));
        }
        let entry = self.sources.get_mut(&media).expect("inserted above");
        entry.2 = self.tick;
        Ok(&mut entry.0)
    }

    /// Shows the frame at timeline time `t` (seconds).
    pub fn seek(&mut self, t: f64, cancelled: &dyn Fn() -> bool) -> Result<Option<Shown>, Error> {
        // The last frame starting before the end, partial frames included.
        let duration = self.project.duration();
        let last = if duration > Time::ZERO { (duration - Time(1)).frames(self.rate) } else { 0 };
        let index = Time::from_secs_f64(t.max(0.0)).frames(self.rate).min(last);
        self.current = None;
        self.frame_at(index, false, cancelled)
    }

    /// The next timeline frame for playback, or `None` at the end. Frames
    /// before `drop_before` (seconds) are skipped to catch up with the clock.
    pub fn next(&mut self, drop_before: Option<f64>) -> Result<Option<Shown>, Error> {
        let mut index = self.index.map_or(0, |i| i + 1);
        if let Some(t) = drop_before {
            index = index.max(Time::from_secs_f64(t).frames(self.rate));
        }
        if Time::from_frames(index, self.rate) >= self.project.duration() {
            return Ok(None);
        }
        let shown = self.frame_at(index, true, &|| false)?;
        self.prepare_next_cut(index);
        Ok(shown)
    }

    /// The first cut within [`PREPARE_AHEAD_SECS`] after timeline frame
    /// `index` where a different clip comes on screen, if any.
    fn next_cut(&self, index: i64) -> Option<Cut> {
        let frame = self.rate.frame();
        let now = Time::from_frames(index, self.rate);
        let horizon = now + Time::from_secs_f64(PREPARE_AHEAD_SECS);
        let on_screen = self.current.as_ref().map(|c| c.clip);
        // Where the picture can change: any video clip's start or end.
        let mut edges: Vec<Time> = self
            .project
            .tracks
            .iter()
            .filter(|t| t.kind == TrackKind::Video)
            .flat_map(|t| t.clips.iter().flat_map(|c| [c.start, c.end()]))
            .filter(|&e| e > now && e <= horizon)
            .collect();
        edges.sort();
        edges.dedup();
        for edge in edges {
            // The first timeline frame at or after the edge.
            let at = (edge.0 + frame.0 - 1).div_euclid(frame.0);
            let t = Time::from_frames(at, self.rate);
            let Some(clip) = self.top_clip(t) else { continue };
            if Some(clip.id) == on_screen {
                continue;
            }
            let path = decode_path(self.paths.as_ref(), &self.project.media.get(&clip.media)?.path);
            let source_time = (clip.source_in + (t - clip.start)).as_secs_f64();
            return Some(Cut { index: at, clip, path, source_time });
        }
        None
    }

    fn prepare_next_cut(&mut self, index: i64) {
        let Some(cut) = self.next_cut(index) else { return };
        if self.wanted.as_ref() != Some(&cut) {
            self.preparer.request(cut.clone());
            self.wanted = Some(cut);
        }
    }

    fn frame_at(&mut self, index: i64, playback: bool, cancelled: &dyn Fn() -> bool) -> Result<Option<Shown>, Error> {
        let t = Time::from_frames(index, self.rate);
        let time = t.as_secs_f64();
        self.index = Some(index);
        let Some(clip) = self.top_clip(t) else {
            self.current = None;
            return Ok(Some(Shown { frame: self.black.clone(), time, exact: true, decoded: 0, cached: true, prepared: false }));
        };
        let source_time = (clip.source_in + (t - clip.start)).as_secs_f64();

        // Playing on through the same clip: decode forward from where it is.
        if playback && self.current.as_ref().is_some_and(|c| c.clip == clip.id) {
            let mut current = self.current.take().expect("checked above");
            let eps = self.source(clip.media)?.frame_duration() * 0.01;
            loop {
                if current.ahead.is_none() && !current.ended {
                    // No frame dropping here: with variable frame rate a
                    // nominal-duration drop could skip the frame covering
                    // `source_time`. The loop keeps the last frame at or
                    // before it, converting a few extra when behind.
                    current.ahead = self.source(clip.media)?.next(None)?;
                    current.ended = current.ahead.is_none();
                }
                match current.ahead.take() {
                    Some(a) if a.pts <= source_time + eps => current.frame = a,
                    other => {
                        current.ahead = other;
                        break;
                    }
                }
            }
            let frame = current.frame.clone();
            self.current = Some(current);
            return Ok(Some(Shown { frame, time, exact: true, decoded: 0, cached: false, prepared: false }));
        }

        // A cut that was prepared ahead: take over its decoder.
        if playback
            && let Some(cut) = self.wanted.take_if(|c| c.index == index && c.clip == clip)
            && let Some(prepared) = self.preparer.take(&cut)
        {
            let (source, seek) = FrameSource::prepared(prepared);
            self.sources.remove(&clip.media);
            self.make_room();
            self.tick += 1;
            self.sources.insert(clip.media, (source, cut.path, self.tick));
            self.current = Some(Current { clip: clip.id, frame: seek.frame.clone(), ahead: None, ended: false });
            return Ok(Some(Shown { frame: seek.frame, time, exact: true, decoded: seek.decoded, cached: false, prepared: true }));
        }

        // A new clip (a cut), or a seek: position its media.
        let Some(seek) = self.source(clip.media)?.seek_cancellable(source_time, cancelled)? else {
            self.current = None;
            return Ok(Some(Shown { frame: self.black.clone(), time, exact: true, decoded: 0, cached: true, prepared: false }));
        };
        self.current = Some(Current { clip: clip.id, frame: seek.frame.clone(), ahead: None, ended: false });
        Ok(Some(Shown { frame: seek.frame, time, exact: seek.exact, decoded: seek.decoded, cached: seek.cached, prepared: false }))
    }
}

/// A small black frame; the renderer scales it to the preview.
fn black_frame(display_aspect: f64) -> VideoFrame {
    let plane = |value: u8, size: u32| Plane { data: vec![value; (size * size) as usize], stride: size, width: size, height: size };
    VideoFrame { planes: [plane(16, 16), plane(128, 8), plane(128, 8)], pts: 0.0, display_aspect, matrix: 0, full_range: false }
}

fn decode_path(paths: Option<&MediaPaths>, original: &Path) -> PathBuf {
    paths.and_then(|p| p(original)).unwrap_or_else(|| original.to_path_buf())
}
