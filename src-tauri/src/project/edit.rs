//! Editing operations built from primitive [`Op`]s. Each returns the ops for
//! one undo step without applying them, so the caller (the UI, or an agent
//! changeset) decides whether and when they land.

use std::path::PathBuf;

use super::model::{Clip, ClipId, EditError, Media, MediaId, Op, Project, Track, TrackId, TrackKind};
use super::time::Time;

/// Registers a source file.
pub fn add_media(project: &Project, path: PathBuf, duration: Time, has_video: bool, has_audio: bool) -> Op {
    let id = MediaId(project.new_id());
    Op::AddMedia { media: Media { id, path, duration, has_video, has_audio } }
}

pub fn add_track(project: &Project, kind: TrackKind, name: impl Into<String>, index: usize) -> Op {
    let id = TrackId(project.new_id());
    Op::AddTrack { index, track: Track { id, kind, name: name.into(), clips: Vec::new() } }
}

/// The whole of `media` placed at the end of `track`.
pub fn append(project: &Project, track: TrackId, media: MediaId) -> Result<Op, EditError> {
    let start = project.track(track).ok_or(EditError::UnknownTrack(track))?.end();
    let duration = project.media.get(&media).ok_or(EditError::UnknownMedia(media))?.duration;
    let id = ClipId(project.new_id());
    Ok(Op::AddClip { track, clip: Clip { id, media, start, source_in: Time::ZERO, duration, sound: true } })
}

/// Splits a clip in two at timeline time `at`.
pub fn split(project: &Project, clip: ClipId, at: Time) -> Result<Vec<Op>, EditError> {
    let (track, c) = project.clip(clip).ok_or(EditError::UnknownClip(clip))?;
    if at <= c.start || at >= c.end() {
        return Err(EditError::BadRange(clip));
    }
    let (track, c) = (track.id, c.clone());
    let head = Clip { duration: at - c.start, ..c.clone() };
    let tail = Clip {
        id: ClipId(project.new_id()),
        start: at,
        source_in: c.source_in + (at - c.start),
        duration: c.end() - at,
        media: c.media,
        sound: c.sound,
    };
    Ok(vec![Op::SetClip { track, clip: head }, Op::AddClip { track, clip: tail }])
}

/// Removes timeline time `[start, end)` from every track and closes the gap,
/// keeping all tracks in sync. This is "cut the silences": everything after
/// the range moves earlier by its length.
pub fn ripple_delete(project: &Project, start: Time, end: Time) -> Result<Vec<Op>, EditError> {
    if start < Time::ZERO || end <= start {
        return Ok(Vec::new());
    }
    let len = end - start;
    let mut ops = Vec::new();
    let tracks: Vec<(TrackId, Vec<Clip>)> = project.tracks.iter().map(|t| (t.id, t.clips.clone())).collect();
    for (track, clips) in tracks {
        // Ordered so no intermediate state overlaps: clear the range, then
        // trim into it, then shift what follows (clips are already sorted).
        let mut removes = Vec::new();
        let mut trims = Vec::new();
        let mut shifts = Vec::new();
        for c in clips {
            if c.end() <= start {
                continue;
            }
            if c.start >= end {
                shifts.push(Op::SetClip { track, clip: Clip { start: c.start - len, ..c } });
            } else if c.start >= start && c.end() <= end {
                removes.push(Op::RemoveClip { id: c.id });
            } else if c.start < start && c.end() > end {
                // Spans the range: keep the head, and the tail as a new clip
                // butted up to it.
                let tail = Clip {
                    id: ClipId(project.new_id()),
                    media: c.media,
                    start,
                    source_in: c.source_in + (end - c.start),
                    duration: c.end() - end,
                    sound: c.sound,
                };
                trims.push(Op::SetClip { track, clip: Clip { duration: start - c.start, ..c } });
                trims.push(Op::AddClip { track, clip: tail });
            } else if c.start < start {
                trims.push(Op::SetClip { track, clip: Clip { duration: start - c.start, ..c } });
            } else {
                let cut = end - c.start;
                trims.push(Op::SetClip {
                    track,
                    clip: Clip { start, source_in: c.source_in + cut, duration: c.duration - cut, ..c },
                });
            }
        }
        ops.extend(removes);
        ops.extend(trims);
        ops.extend(shifts);
    }
    Ok(ops)
}

/// Moves a clip's own sound to a clip of its own on `audio_track`, at the
/// same time and source range, so it can be trimmed or moved separately
/// (e.g. to let the sound start before the picture cuts).
pub fn detach_sound(project: &Project, clip: ClipId, audio_track: TrackId) -> Result<Vec<Op>, EditError> {
    let (track, c) = project.clip(clip).ok_or(EditError::UnknownClip(clip))?;
    let target = project.track(audio_track).ok_or(EditError::UnknownTrack(audio_track))?;
    let has_audio = project.media.get(&c.media).is_some_and(|m| m.has_audio);
    if track.kind != TrackKind::Video || !c.sound || !has_audio || target.kind != TrackKind::Audio {
        return Err(EditError::WrongTrackKind { clip, track: audio_track });
    }
    let sound = Clip { id: ClipId(project.new_id()), sound: true, ..c.clone() };
    Ok(vec![
        Op::SetClip { track: track.id, clip: Clip { sound: false, ..c.clone() } },
        Op::AddClip { track: audio_track, clip: sound },
    ])
}
