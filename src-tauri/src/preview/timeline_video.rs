//! The timeline's picture: for each frame at the project's frame rate, the
//! top video clip at that time, mapped into its media and decoded through
//! that media's [`FrameSource`] (and its frame cache). Gaps are black.
//! Media at a different frame rate is shown frame-on-screen style: each
//! timeline frame shows the media frame covering its time.

use std::collections::HashMap;
use std::sync::Arc;

use super::decode::Error;
use super::frames::FrameSource;
use super::{Plane, VideoFrame};
use crate::project::{Clip, ClipId, MediaId, Project, Rate, Time, TrackKind};

/// Media files kept open at once. Each holds a decoder and a frame cache.
const MAX_OPEN_SOURCES: usize = 4;

/// One timeline frame, ready to show.
pub struct Shown {
    pub frame: Arc<VideoFrame>,
    /// Timeline time, seconds.
    pub time: f64,
    pub exact: bool,
    /// Frames decoded to produce it; 0 when it came from a cache.
    pub decoded: u32,
    pub cached: bool,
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
    sources: HashMap<MediaId, (FrameSource, u64)>,
    tick: u64,
    current: Option<Current>,
    /// Index of the timeline frame last shown.
    index: Option<i64>,
    black: Arc<VideoFrame>,
}

impl TimelineVideo {
    pub fn new(project: Arc<Project>) -> Self {
        Self::reusing(project, None)
    }

    /// Plays `project`, keeping `previous`'s open media (and their frame
    /// caches) that it still uses, so an edit doesn't re-decode what is on
    /// screen.
    pub fn reusing(project: Arc<Project>, previous: Option<TimelineVideo>) -> Self {
        let rate = project.settings.rate;
        let aspect = f64::from(project.settings.width) / f64::from(project.settings.height);
        let mut sources = HashMap::new();
        if let Some(previous) = previous {
            for (id, source) in previous.sources {
                let same_file = project.media.get(&id).zip(previous.project.media.get(&id)).is_some_and(|(a, b)| a.path == b.path);
                if same_file {
                    sources.insert(id, source);
                }
            }
        }
        Self {
            project,
            rate,
            sources,
            tick: 0,
            current: None,
            index: None,
            black: Arc::new(black_frame(aspect)),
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
            .filter(|tr| tr.kind == TrackKind::Video)
            .find_map(|tr| tr.clip_at(t))
            .cloned()
    }

    fn source(&mut self, media: MediaId) -> Result<&mut FrameSource, Error> {
        self.tick += 1;
        if !self.sources.contains_key(&media) {
            if self.sources.len() >= MAX_OPEN_SOURCES {
                let current = self.current.as_ref().and_then(|c| {
                    self.project.clip(c.clip).map(|(_, clip)| clip.media)
                });
                let oldest = self
                    .sources
                    .iter()
                    .filter(|(id, _)| Some(**id) != current)
                    .min_by_key(|(_, (_, used))| *used)
                    .map(|(id, _)| *id);
                if let Some(id) = oldest {
                    self.sources.remove(&id);
                }
            }
            let path = &self.project.media.get(&media).ok_or(Error::StreamNotFound)?.path;
            let (source, _) = FrameSource::open(path)?;
            self.sources.insert(media, (source, 0));
        }
        let entry = self.sources.get_mut(&media).expect("inserted above");
        entry.1 = self.tick;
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
        self.frame_at(index, true, &|| false)
    }

    fn frame_at(&mut self, index: i64, playback: bool, cancelled: &dyn Fn() -> bool) -> Result<Option<Shown>, Error> {
        let t = Time::from_frames(index, self.rate);
        let time = t.as_secs_f64();
        self.index = Some(index);
        let Some(clip) = self.top_clip(t) else {
            self.current = None;
            return Ok(Some(Shown { frame: self.black.clone(), time, exact: true, decoded: 0, cached: true }));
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
            return Ok(Some(Shown { frame, time, exact: true, decoded: 0, cached: false }));
        }

        // A new clip (a cut), or a seek: position its media.
        let Some(seek) = self.source(clip.media)?.seek_cancellable(source_time, cancelled)? else {
            self.current = None;
            return Ok(Some(Shown { frame: self.black.clone(), time, exact: true, decoded: 0, cached: true }));
        };
        self.current = Some(Current { clip: clip.id, frame: seek.frame.clone(), ahead: None, ended: false });
        Ok(Some(Shown { frame: seek.frame, time, exact: seek.exact, decoded: seek.decoded, cached: seek.cached }))
    }
}

/// A small black frame; the renderer scales it to the preview.
fn black_frame(display_aspect: f64) -> VideoFrame {
    let plane = |value: u8, size: u32| Plane { data: vec![value; (size * size) as usize], stride: size, width: size, height: size };
    VideoFrame { planes: [plane(16, 16), plane(128, 8), plane(128, 8)], pts: 0.0, display_aspect, matrix: 0, full_range: false }
}
