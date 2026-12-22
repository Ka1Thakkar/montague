//! Editing operations built from primitive [`Op`]s. Each returns the ops for
//! one undo step without applying them, so the caller (the UI, or an agent
//! changeset) decides whether and when they land.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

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

/// Media a cut took out, still there to bring back: between two clips of
/// one file that meet on a track, the stretch of the file between them;
/// before the first clip of a track starting at zero, what precedes it; and
/// after a track's last clip, the rest of the file. In the media's own time.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Cut {
    pub track: TrackId,
    /// Where on the timeline it was taken out.
    pub at: Time,
    pub media: MediaId,
    pub from: Time,
    pub to: Time,
}

/// Every cut in the project, track by track, in timeline order.
pub fn cuts(project: &Project) -> Vec<Cut> {
    let mut out = Vec::new();
    for track in &project.tracks {
        let clips = &track.clips;
        let source_end = |c: &Clip| c.source_in + c.duration;
        let cut = |at: Time, media: MediaId, from: Time, to: Time| Cut { track: track.id, at, media, from, to };
        if let Some(first) = clips.first()
            && first.start == Time::ZERO
            && first.source_in > Time::ZERO
        {
            out.push(cut(Time::ZERO, first.media, Time::ZERO, first.source_in));
        }
        for pair in clips.windows(2) {
            let (a, b) = (&pair[0], &pair[1]);
            if a.media == b.media && a.end() == b.start && source_end(a) < b.source_in {
                out.push(cut(b.start, a.media, source_end(a), b.source_in));
            }
        }
        if let Some(last) = clips.last()
            && let Some(media) = project.media.get(&last.media)
            && source_end(last) < media.duration
        {
            out.push(cut(last.end(), last.media, source_end(last), media.duration));
        }
    }
    out
}

/// The cut that took out `[from, to)` of `media`, give or take `slack` at
/// its ends; the one nearest timeline time `near` when there are several.
pub fn find_cut(project: &Project, media: MediaId, from: Time, to: Time, near: Time, slack: Time) -> Option<Cut> {
    let holds = |c: &Cut| c.media == media && c.from <= from + slack && to <= c.to + slack && from < c.to && c.from < to;
    cuts(project).into_iter().filter(holds).min_by_key(|c| (c.at.0 - near.0).abs())
}

/// Brings back `[from, to)`, all or part of what `cut` took out. Every track
/// makes room, so they stay in sync, and one cut at the same time gets the
/// same stretch of its own back (the music under a cut talk, or the talk's
/// detached sound). What was cut off the end of a track just grows into the
/// space after it.
pub fn restore(project: &Project, cut: &Cut, from: Time, to: Time) -> Vec<Op> {
    let (at, offset, len) = (cut.at, from - cut.from, to - from);
    let here: Vec<Cut> = cuts(project).into_iter().filter(|c| c.at == at && c.to - c.from >= offset + len).collect();
    let cut_on = |track: &Track| here.iter().find(|c| c.track == track.id);
    let ripple = project.tracks.iter().any(|t| cut_on(t).is_some() && t.clips.iter().any(|c| c.start == at));

    let mut removes = Vec::new();
    let mut shifts = Vec::new();
    let mut places = Vec::new();
    for track in &project.tracks {
        // What this track gets back, if it was cut here too.
        let back = cut_on(track).map(|c| (c.media, c.from + offset, c.from + offset + len));
        let beside = |edge: &dyn Fn(&Clip) -> Time| back.and_then(|(m, _, _)| track.clips.iter().find(|c| c.media == m && edge(c) == at));
        let (before, after) = (beside(&Clip::end), beside(&|c| c.start));
        let sound = before.or(after).is_none_or(|c| c.sound);
        // It joins the clips either side when it reaches them.
        let join_before = before.filter(|b| back.is_some_and(|(_, from, _)| b.source_in + b.duration == from));
        let join_after = after.filter(|a| a.sound == sound && back.is_some_and(|(_, _, to)| a.source_in == to));
        for c in track.clips.iter().filter(|_| ripple) {
            if c.start >= at && Some(c.id) != join_after.map(|a| a.id) {
                shifts.push((c.start, Op::SetClip { track: track.id, clip: Clip { start: c.start + len, ..c.clone() } }));
            } else if c.start < at && c.end() > at {
                // Lies across the cut: what follows it moves with the rest.
                let head = at - c.start;
                places.push(Op::SetClip { track: track.id, clip: Clip { duration: head, ..c.clone() } });
                places.push(Op::AddClip {
                    track: track.id,
                    clip: Clip {
                        id: ClipId(project.new_id()),
                        start: at + len,
                        source_in: c.source_in + head,
                        duration: c.duration - head,
                        ..c.clone()
                    },
                });
            }
        }
        let Some((media, from, _)) = back else { continue };
        if let Some(a) = join_after {
            removes.push(Op::RemoveClip { id: a.id });
        }
        let duration = len + join_after.map_or(Time::ZERO, |a| a.duration);
        places.push(match join_before {
            Some(b) => Op::SetClip { track: track.id, clip: Clip { duration: b.duration + duration, ..b.clone() } },
            None => Op::AddClip {
                track: track.id,
                clip: Clip { id: ClipId(project.new_id()), media, start: at, source_in: from, duration, sound },
            },
        });
    }
    // Latest first, so nothing lands on a clip that hasn't moved yet.
    shifts.sort_by_key(|(start, _)| std::cmp::Reverse(*start));
    removes.into_iter().chain(shifts.into_iter().map(|(_, op)| op)).chain(places).collect()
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

/// Which end of a clip a trim moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Edge {
    Start,
    End,
}

/// Moves one edge of a clip to timeline time `to`, showing more or less of
/// its media; the other edge stays put. The edge stops at the media's own
/// start or end, at the neighbouring clips on the track, at zero, and
/// `min_length` short of the other edge. Returns `None` when the edge would
/// not move.
pub fn trim(project: &Project, clip: ClipId, edge: Edge, to: Time, min_length: Time) -> Result<Option<Op>, EditError> {
    let (ti, ci) = project.find_clip(clip).ok_or(EditError::UnknownClip(clip))?;
    let track = &project.tracks[ti];
    let c = &track.clips[ci];
    let media = project.media.get(&c.media).ok_or(EditError::UnknownMedia(c.media))?;
    let prev_end = ci.checked_sub(1).map_or(Time::ZERO, |i| track.clips[i].end());
    let next_start = track.clips.get(ci + 1).map(|n| n.start);
    let (lo, hi) = match edge {
        Edge::Start => ((c.start - c.source_in).max(prev_end), c.end() - min_length),
        Edge::End => {
            let media_end = c.start + (media.duration - c.source_in);
            (c.start + min_length, next_start.map_or(media_end, |n| n.min(media_end)))
        }
    };
    if lo > hi {
        return Err(EditError::BadRange(clip));
    }
    let to = to.clamp(lo, hi);
    let new = match edge {
        Edge::Start => Clip { start: to, source_in: c.source_in + (to - c.start), duration: c.end() - to, ..c.clone() },
        Edge::End => Clip { duration: to - c.start, ..c.clone() },
    };
    Ok((new != *c).then_some(Op::SetClip { track: track.id, clip: new }))
}

/// Moves clips by `by` along the timeline, and onto `to_track` when given.
/// They keep their spacing. If the exact spot would overlap other clips,
/// they go to the nearest free spot instead (butted up against a neighbour),
/// the way a clip dragged into another stops at its edge. Returns no ops
/// when nothing would move or there is no free spot.
pub fn move_clips(project: &Project, clips: &[ClipId], by: Time, to_track: Option<TrackId>) -> Result<Vec<Op>, EditError> {
    let mut moving: Vec<(TrackId, Clip)> = Vec::new();
    for &id in clips {
        let (track, c) = project.clip(id).ok_or(EditError::UnknownClip(id))?;
        if !moving.iter().any(|(_, m)| m.id == id) {
            moving.push((to_track.unwrap_or(track.id), c.clone()));
        }
    }
    if let Some(t) = to_track {
        project.track(t).ok_or(EditError::UnknownTrack(t))?;
    }
    let ids: Vec<ClipId> = moving.iter().map(|(_, c)| c.id).collect();
    let obstacles = |track: TrackId| {
        project.track(track).into_iter().flat_map(|t| t.clips.iter()).filter(|c| !ids.contains(&c.id))
    };
    let fits = |d: Time| {
        moving.iter().all(|(t, m)| {
            let (s, e) = (m.start + d, m.end() + d);
            s >= Time::ZERO && obstacles(*t).all(|o| e <= o.start || s >= o.end())
        })
    };
    // The best spot is `by` itself, or one where a moved clip touches an
    // obstacle or the timeline's start.
    let mut candidates = vec![by, Time::ZERO];
    for (t, m) in &moving {
        candidates.push(-m.start);
        for o in obstacles(*t) {
            candidates.push(o.start - m.end());
            candidates.push(o.end() - m.start);
        }
    }
    let Some(d) =
        candidates.into_iter().filter(|&d| fits(d)).min_by_key(|&d| ((d - by).0.unsigned_abs(), d.0.unsigned_abs()))
    else {
        return Ok(Vec::new());
    };
    let changes_track = moving.iter().any(|(t, m)| project.clip(m.id).is_some_and(|(own, _)| own.id != *t));
    if d == Time::ZERO && !changes_track {
        return Ok(Vec::new());
    }
    // Remove first, then add back, so no step overlaps a clip that is itself
    // about to move.
    let mut ops: Vec<Op> = moving.iter().map(|(_, m)| Op::RemoveClip { id: m.id }).collect();
    ops.extend(moving.into_iter().map(|(track, m)| Op::AddClip { track, clip: Clip { start: m.start + d, ..m } }));
    Ok(ops)
}
