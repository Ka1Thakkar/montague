//! Frames ready for the renderer: the decoder plus a cache of recently decoded
//! frames, so stepping and scrubbing backward don't go back to a keyframe and
//! decode the whole GOP again for every frame.
//!
//! Independent of Tauri, like `decode`, so headless tests and the bench use it.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use super::decode::{Converter, Decoded, Error, Media, MediaInfo, SeekResult};
use super::VideoFrame;

/// How far before a seek target decoded frames are kept. Covers holding the
/// left arrow for a second without another keyframe seek.
const CACHE_WINDOW_SECS: f64 = 1.5;

/// Memory the cache may hold. About 120 frames of 1080p or 30 of 4K.
const CACHE_BUDGET_BYTES: usize = 384 << 20;

/// While catching up with the audio clock, drop at most this many frames in a
/// row before showing one, so the picture keeps moving.
const MAX_DROPPED: u32 = 12;

/// A frame decoded during a seek is kept as-is (a reference to the decoder's
/// buffer, no copy) and only converted when it is actually shown.
enum Entry {
    Raw(Decoded),
    Ready(Arc<VideoFrame>),
}

struct Cached {
    time: f64,
    /// Start of the next frame, once it has been decoded. Until then the frame
    /// only answers for its own start time: with variable frame rate, the
    /// nominal duration can overrun the real one.
    end: Option<f64>,
    entry: Entry,
    bytes: usize,
}

/// Decoded frames keyed by start time. When over budget it evicts the frames
/// farthest from where the user is looking.
pub struct FrameCache {
    frames: BTreeMap<i64, Cached>,
    bytes: usize,
    budget: usize,
}

fn key(t: f64) -> i64 {
    (t * 1e6).round() as i64
}

pub(super) fn ready_bytes(frame: &VideoFrame) -> usize {
    frame.planes.iter().chain(&frame.alpha).map(|p| p.data.len()).sum()
}

/// Notes each decoded frame's start as the end of the one before it, when
/// the decoder produced them back to back.
fn link(cache: &mut FrameCache, previous: &mut Option<f64>, d: &Decoded) {
    if d.continues
        && let Some(p) = *previous
        && d.time > p
    {
        cache.set_end(p, d.time);
    }
    if previous.is_none_or(|p| d.time != p) {
        *previous = Some(d.time);
    }
}

impl FrameCache {
    pub fn new(budget: usize) -> Self {
        Self { frames: BTreeMap::new(), bytes: 0, budget }
    }

    pub fn len(&self) -> usize {
        self.frames.len()
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    pub fn clear(&mut self) {
        self.frames.clear();
        self.bytes = 0;
    }

    fn insert(&mut self, time: f64, entry: Entry, bytes: usize, focus: f64) {
        let mut end = None;
        if let Some(old) = self.frames.insert(key(time), Cached { time, end: None, entry, bytes }) {
            self.bytes -= old.bytes;
            end = old.end;
        }
        if let Some(c) = self.frames.get_mut(&key(time)) {
            c.end = end;
        }
        self.bytes += bytes;
        // The farthest frame from `focus` is always the first or the last.
        while self.bytes > self.budget && self.frames.len() > 1 {
            let first = self.frames.first_key_value().map(|(_, c)| (focus - c.time).abs());
            let last = self.frames.last_key_value().map(|(_, c)| (c.time - focus).abs());
            let evicted = if first >= last { self.frames.pop_first() } else { self.frames.pop_last() };
            if let Some((_, c)) = evicted {
                self.bytes -= c.bytes;
            }
        }
    }

    pub fn insert_ready(&mut self, frame: Arc<VideoFrame>, focus: f64) {
        let bytes = ready_bytes(&frame);
        self.insert(frame.pts, Entry::Ready(frame), bytes, focus);
    }

    fn insert_raw(&mut self, decoded: Decoded, focus: f64) {
        let bytes = decoded.size();
        self.insert(decoded.time, Entry::Raw(decoded), bytes, focus);
    }

    /// Records that the frame starting at `time` ends at `end`.
    fn set_end(&mut self, time: f64, end: f64) {
        if let Some(c) = self.frames.get_mut(&key(time)) {
            c.end = Some(end);
        }
    }

    /// Key of the cached frame on screen at `t`: the last one starting at or
    /// before `t`, if `t` is known to fall before the next frame.
    fn find(&self, t: f64, frame_duration: f64) -> Option<i64> {
        let eps = frame_duration * 0.01;
        let (&k, c) = self.frames.range(..=key(t + eps)).next_back()?;
        let covered = match c.end {
            Some(end) => t < end - eps,
            None => (t - c.time).abs() <= eps,
        };
        covered.then_some(k)
    }

    /// The frame for key `k`, converting (once) if it was cached raw.
    fn get(&mut self, k: i64, converter: &mut Converter) -> Option<Result<Arc<VideoFrame>, Error>> {
        let cached = self.frames.get_mut(&k)?;
        if let Entry::Raw(decoded) = &cached.entry {
            let frame = match converter.convert(decoded) {
                Ok(f) => Arc::new(f),
                Err(e) => return Some(Err(e)),
            };
            let bytes = ready_bytes(&frame);
            self.bytes = self.bytes - cached.bytes + bytes;
            cached.bytes = bytes;
            cached.entry = Entry::Ready(frame);
        }
        match &cached.entry {
            Entry::Ready(f) => Some(Ok(f.clone())),
            Entry::Raw(_) => unreachable!(),
        }
    }
}

/// What a [`FrameSource::seek`] produced.
pub struct Seek {
    pub frame: Arc<VideoFrame>,
    /// False when cancelled part way: the closest frame decoded so far.
    pub exact: bool,
    /// Frames decoded to get here; 0 on a cache hit.
    pub decoded: u32,
    pub cached: bool,
}

/// A media file opened and positioned on another thread, so playback can
/// cut to it without waiting for the open and the seek. The decoder moves
/// across threads; the pixel converter doesn't, so the first frame arrives
/// converted and the [`FrameSource`] made from it starts a converter of its
/// own.
pub struct Prepared {
    media: Media,
    frame: Arc<VideoFrame>,
    decoded: u32,
}

impl Prepared {
    /// Opens `path` and seeks frame-accurately to `t` (media seconds). `None`
    /// when the media has no frame there, or the seek was cancelled before
    /// reaching it.
    pub fn open(path: &Path, t: f64, cancelled: &dyn Fn() -> bool) -> Result<Option<Prepared>, Error> {
        let (mut media, _) = Media::open(path)?;
        let (result, decoded) = media.seek_cancellable(t, cancelled, &mut |_| {})?;
        let SeekResult::Exact(d) = result else { return Ok(None) };
        let frame = Arc::new(Converter::default().convert(&d)?);
        Ok(Some(Prepared { media, frame, decoded }))
    }

    /// Start of the frame it is positioned on, media seconds.
    pub fn time(&self) -> f64 {
        self.frame.pts
    }
}

pub struct FrameSource {
    media: Media,
    converter: Converter,
    cache: FrameCache,
    /// Time of the last frame handed out by `seek` or `next`.
    position: Option<f64>,
    /// Time of the last frame the decoder produced for display. When it
    /// differs from `position` (a cache hit), playback must reposition the
    /// decoder first.
    decoder_at: Option<f64>,
    /// Start of the last frame the decoder produced, for [`link`].
    last_decoded: Option<f64>,
}

impl FrameSource {
    pub fn open(path: &Path) -> Result<(Self, MediaInfo), Error> {
        let (media, info) = Media::open(path)?;
        Ok((Self::new(media), info))
    }

    pub fn new(media: Media) -> Self {
        Self {
            media,
            converter: Converter::default(),
            cache: FrameCache::new(CACHE_BUDGET_BYTES),
            position: None,
            decoder_at: None,
            last_decoded: None,
        }
    }

    /// Takes over a decoder prepared elsewhere, positioned on its frame, so
    /// [`FrameSource::next`] carries on from there.
    pub fn prepared(p: Prepared) -> (Self, Seek) {
        let mut source = Self::new(p.media);
        source.position = Some(p.frame.pts);
        source.decoder_at = Some(p.frame.pts);
        (source, Seek { frame: p.frame, exact: true, decoded: p.decoded, cached: false })
    }

    pub fn media(&self) -> &Media {
        &self.media
    }

    pub fn cache(&self) -> &FrameCache {
        &self.cache
    }

    pub fn frame_duration(&self) -> f64 {
        self.media.frame_duration()
    }

    pub fn seek(&mut self, t: f64) -> Result<Option<Seek>, Error> {
        self.seek_cancellable(t, &|| false)
    }

    /// Frame-accurate seek, answered from the cache when possible.
    pub fn seek_cancellable(&mut self, t: f64, cancelled: &dyn Fn() -> bool) -> Result<Option<Seek>, Error> {
        let fd = self.media.frame_duration();
        let t = t.clamp(0.0, (self.media.duration - fd).max(0.0));
        if let Some(k) = self.cache.find(t, fd)
            && let Some(frame) = self.cache.get(k, &mut self.converter)
        {
            let frame = frame?;
            self.position = Some(frame.pts);
            return Ok(Some(Seek { frame, exact: true, decoded: 0, cached: true }));
        }

        // Keep the frames decoded on the way that a backward step would want.
        let cache = &mut self.cache;
        let last_decoded = &mut self.last_decoded;
        let mut keep = |d: &Decoded| {
            link(cache, last_decoded, d);
            if d.time >= t - CACHE_WINDOW_SECS
                && d.time <= t + fd
                && let Ok(shared) = d.share()
            {
                cache.insert_raw(shared, t);
            }
        };
        let (result, decoded) = self.media.seek_cancellable(t, cancelled, &mut keep)?;
        let (d, exact) = match result {
            SeekResult::Exact(d) => (d, true),
            SeekResult::Approximate(d) => (d, false),
            SeekResult::Nothing => return Ok(None),
        };
        let frame = match self.cache.get(key(d.time), &mut self.converter) {
            Some(f) => f?,
            None => Arc::new(self.converter.convert(&d)?),
        };
        self.position = Some(d.time);
        self.decoder_at = Some(d.time);
        Ok(Some(Seek { frame, exact, decoded, cached: false }))
    }

    /// The next frame for playback, or `None` at the end. Frames that would
    /// end before `drop_before` are skipped without converting them (up to a
    /// limit), to catch up with the audio clock.
    pub fn next(&mut self, drop_before: Option<f64>) -> Result<Option<Arc<VideoFrame>>, Error> {
        if self.decoder_at != self.position
            && let Some(p) = self.position
        {
            // Shown from the cache: put the decoder just after that frame.
            let cache = &mut self.cache;
            let last_decoded = &mut self.last_decoded;
            let (result, _) = self.media.seek_cancellable(p, &|| false, &mut |d| link(cache, last_decoded, d))?;
            if let SeekResult::Exact(d) | SeekResult::Approximate(d) = result {
                self.decoder_at = Some(d.time);
            }
        }
        let fd = self.media.frame_duration();
        let mut dropped = 0;
        loop {
            let Some(d) = self.media.next_frame()? else { return Ok(None) };
            link(&mut self.cache, &mut self.last_decoded, &d);
            self.decoder_at = Some(d.time);
            self.position = Some(d.time);
            if drop_before.is_some_and(|min| d.time + fd <= min + fd * 0.01) && dropped < MAX_DROPPED {
                dropped += 1;
                continue;
            }
            let frame = Arc::new(self.converter.convert(&d)?);
            self.cache.insert_ready(frame.clone(), d.time);
            // A lookahead frame was linked when first decoded; keep its end.
            return Ok(Some(frame));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::Plane;

    fn frame(pts: f64, bytes: usize) -> Arc<VideoFrame> {
        Arc::new(VideoFrame {
            planes: std::array::from_fn(|i| Plane {
                data: vec![0; if i == 0 { bytes } else { 0 }],
                stride: 1,
                width: 1,
                height: 1,
            }),
            pts,
            display_aspect: 1.0,
            matrix: 0,
            full_range: false,
            alpha: None,
        })
    }

    const FD: f64 = 1.0 / 30.0;

    /// Frames at `times`, each linked to the next as if decoded in a run.
    fn run(cache: &mut FrameCache, times: &[f64]) {
        for (i, &t) in times.iter().enumerate() {
            cache.insert_ready(frame(t, 1), 0.0);
            if i > 0 {
                cache.set_end(times[i - 1], t);
            }
        }
    }

    #[test]
    fn finds_the_frame_covering_a_time() {
        let mut cache = FrameCache::new(usize::MAX);
        let times: Vec<f64> = (0..11).map(|i| i as f64 * FD).collect();
        run(&mut cache, &times);
        let at = |t: f64| cache.find(t, FD).map(|k| k as f64 / 1e6);
        assert!((at(3.5 * FD).unwrap() - 3.0 * FD).abs() < 1e-6);
        // Float error just below a frame start still lands on that frame.
        assert!((at(4.0 * FD - 1e-9).unwrap() - 4.0 * FD).abs() < 1e-6);
        // Past the last linked frame: a miss, not a stale frame.
        assert_eq!(at(10.5 * FD), None);
        assert!((at(10.0 * FD).unwrap() - 10.0 * FD).abs() < 1e-6, "exact start still hits");
        assert_eq!(at(-FD), None);
    }

    #[test]
    fn a_gap_in_the_cache_is_a_miss() {
        let mut cache = FrameCache::new(usize::MAX);
        cache.insert_ready(frame(0.0, 1), 0.0);
        cache.insert_ready(frame(5.0 * FD, 1), 0.0);
        assert!(cache.find(2.5 * FD, FD).is_none());
    }

    #[test]
    fn an_unlinked_frame_does_not_cover_its_nominal_duration() {
        // Variable frame rate: the real next frame (uncached) may start
        // sooner than one nominal duration.
        let mut cache = FrameCache::new(usize::MAX);
        cache.insert_ready(frame(1.0, 1), 0.0);
        assert!(cache.find(1.0, FD).is_some());
        assert!(cache.find(1.0 + FD / 2.0, FD).is_none());
        // A long VFR frame covers its whole real duration once linked.
        cache.set_end(1.0, 2.0);
        assert!(cache.find(1.9, FD).is_some());
    }

    #[test]
    fn evicts_the_frames_farthest_from_focus() {
        let mut cache = FrameCache::new(5);
        run(&mut cache, &[0.0, 1.0, 2.0, 3.0, 4.0]);
        // Over budget with focus at the end: the earliest frames go.
        cache.insert_ready(frame(5.0, 1), 5.0);
        cache.set_end(4.0, 5.0);
        cache.insert_ready(frame(6.0, 1), 6.0);
        cache.set_end(5.0, 6.0);
        cache.insert_ready(frame(7.0, 1), 6.0);
        cache.set_end(6.0, 7.0);
        assert_eq!(cache.len(), 5);
        assert!(cache.find(0.5, 1.0).is_none() && cache.find(2.5, 1.0).is_none());
        assert!(cache.find(6.5, 1.0).is_some());
        // Focus back at the start: the latest frames go.
        cache.insert_ready(frame(2.0, 1), 2.0);
        cache.set_end(2.0, 3.0);
        assert!(cache.find(7.0, 1.0).is_none());
        assert!(cache.find(2.5, 1.0).is_some());
    }

    #[test]
    fn replacing_a_frame_keeps_the_byte_count_right() {
        let mut cache = FrameCache::new(10);
        cache.insert_ready(frame(0.0, 6), 0.0);
        cache.insert_ready(frame(0.0, 6), 0.0);
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.bytes, 6);
    }
}

