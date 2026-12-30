//! Editing operations built from primitive [`Op`]s. Each returns the ops for
//! one undo step without applying them, so the caller (the UI, or an agent
//! changeset) decides whether and when they land.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::keys::{Keys, Prop};
use super::model::{Clip, ClipId, EditError, Level, Media, MediaId, Op, Project, Track, TrackId, TrackKind};
use super::speed::Speed;
use super::time::Time;
use super::transition::{Transition, TransitionKind};

/// Registers a source file.
pub fn add_media(project: &Project, path: PathBuf, duration: Time, has_video: bool, has_audio: bool) -> Op {
    let id = MediaId(project.new_id());
    Op::AddMedia { media: Media { id, path, duration, has_video, has_audio, still: false, aspect: None } }
}

pub fn add_track(project: &Project, kind: TrackKind, name: impl Into<String>, index: usize) -> Op {
    let id = TrackId(project.new_id());
    Op::AddTrack { index, track: Track::new(id, kind, name) }
}

/// The whole of `media` placed at the end of `track`.
pub fn append(project: &Project, track: TrackId, media: MediaId) -> Result<Op, EditError> {
    let start = project.track(track).ok_or(EditError::UnknownTrack(track))?.end();
    let duration = project.media.get(&media).ok_or(EditError::UnknownMedia(media))?.duration;
    let id = ClipId(project.new_id());
    Ok(Op::AddClip { track, clip: Clip { id, media, start, source_in: Time::ZERO, duration, sound: true, level: Default::default(), placement: Default::default(), grade: Default::default(), cut_out: None, zooms: Vec::new(), mount: None, cursor: Default::default(), title: None, card: None, scene: None, enter: None, exit: None, speed: Default::default(), keys: Default::default(), spoken: None, cue: None } })
}

/// The track new footage or sound goes on: the lowest unlocked video track,
/// with the others laid over it, or the first unlocked audio track.
pub(super) fn main_track(project: &Project, kind: TrackKind) -> Option<&Track> {
    let mut open = project.tracks.iter().filter(|t| t.kind == kind && !t.locked && t.subtitles.is_none());
    if kind == TrackKind::Video { open.next_back() } else { open.next() }
}

/// Where a new video track goes to be over the others: below the subtitles.
pub(super) fn top(project: &Project) -> usize {
    project.tracks.iter().take_while(|t| t.subtitles.is_some()).count()
}

/// `c` as two clips meeting at `at`, which is inside it. The first keeps its
/// id and how it comes on, and the second how it goes off.
fn halves(project: &Project, c: &Clip, at: Time) -> (Clip, Clip) {
    let head = Clip { level: Level { fade_out: Time::ZERO, ..c.level }, exit: None, ..c.with_end(at) };
    let tail = Clip { id: ClipId(project.new_id()), level: Level { fade_in: Time::ZERO, ..c.level }, enter: None, ..c.with_start(at) };
    (head, tail)
}

/// Splits a clip in two at timeline time `at`.
pub fn split(project: &Project, clip: ClipId, at: Time) -> Result<Vec<Op>, EditError> {
    let (track, c) = project.clip(clip).ok_or(EditError::UnknownClip(clip))?;
    if at <= c.start || at >= c.end() {
        return Err(EditError::BadRange(clip));
    }
    let (track, c) = (track.id, c.clone());
    let (head, tail) = halves(project, &c, at);
    Ok(vec![Op::SetClip { track, clip: head }, Op::AddClip { track, clip: tail }])
}

/// What takes `[start, end)` out of `track`, leaving a gap. The clips that
/// follow aren't touched.
fn clear(project: &Project, track: &Track, start: Time, end: Time) -> Vec<Op> {
    // Ordered so no step overlaps: clear the range, then trim into it.
    let mut removes = Vec::new();
    let mut trims = Vec::new();
    let track_id = track.id;
    let set = |clip: Clip| Op::SetClip { track: track_id, clip };
    for c in track.clips.iter().filter(|c| c.end() > start && c.start < end) {
        match (c.start < start, c.end() > end) {
            (false, false) => removes.push(Op::RemoveClip { id: c.id }),
            (true, false) => trims.push(set(halves(project, c, start).0)),
            (false, true) => trims.push(set(Clip { id: c.id, ..halves(project, c, end).1 })),
            // Its words would be there twice.
            (true, true) if track.subtitles.is_some() => trims.push(set(halves(project, c, start).0)),
            (true, true) => {
                trims.push(set(halves(project, c, start).0));
                trims.push(Op::AddClip { track: track_id, clip: halves(project, c, end).1 });
            }
        }
    }
    removes.into_iter().chain(trims).collect()
}

/// Moves everything on `track` from `from` on by `by`, ordered so nothing
/// lands on a clip that hasn't moved yet. `cleared` are the ops before it.
fn shift(track: &Track, cleared: &[Op], from: Time, by: Time) -> Vec<Op> {
    // The clips as those ops leave them.
    let mut clips = track.clips.clone();
    for op in cleared {
        match op {
            Op::RemoveClip { id } => clips.retain(|c| c.id != *id),
            Op::SetClip { clip, .. } => {
                clips.retain(|c| c.id != clip.id);
                clips.push(clip.clone());
            }
            Op::AddClip { clip, .. } => clips.push(clip.clone()),
            _ => {}
        }
    }
    clips.retain(|c| c.start >= from);
    clips.sort_by_key(|c| if by < Time::ZERO { c.start } else { -c.start });
    clips.into_iter().map(|c| Op::SetClip { track: track.id, clip: Clip { start: c.start + by, ..c } }).collect()
}

/// Removes timeline time `[start, end)` from every unlocked track and closes
/// the gap, keeping them in sync. This is "cut the silences": everything
/// after the range moves earlier by its length.
pub fn ripple_delete(project: &Project, start: Time, end: Time) -> Result<Vec<Op>, EditError> {
    if start < Time::ZERO || end <= start {
        return Ok(Vec::new());
    }
    let mut ops = Vec::new();
    for track in project.tracks.iter().filter(|t| !t.locked) {
        let cleared = clear(project, track, start, end);
        let moved = shift(track, &cleared, end, start - end);
        ops.extend(cleared);
        ops.extend(moved);
        // A subtitle goes on over the join, as one line.
        if track.subtitles.is_some()
            && let Some(c) = track.clips.iter().find(|c| c.start < start && c.end() > end)
        {
            ops.push(Op::SetClip { track: track.id, clip: c.with_end(c.end() - (end - start)) });
        }
    }
    Ok(ops)
}

/// Opens a gap of `len` at `at` on every unlocked track, splitting clips
/// that lie across it, but for subtitles, which stay whole.
pub fn make_room(project: &Project, at: Time, len: Time) -> Vec<Op> {
    open_gap(project, at, len, &|_| true)
}

/// Moves what starts from `at` on along by `len`, on every unlocked track.
/// Of the clips that lie across it, those `splits` picks are split there and
/// the others play on.
fn open_gap(project: &Project, at: Time, len: Time, splits: &dyn Fn(&Clip) -> bool) -> Vec<Op> {
    let mut ops = Vec::new();
    for track in project.tracks.iter().filter(|t| !t.locked) {
        let split: Vec<Op> = track
            .clips
            .iter()
            .filter(|c| c.start < at && c.end() > at && track.subtitles.is_none() && splits(c))
            .flat_map(|c| {
                let (head, tail) = halves(project, c, at);
                [Op::SetClip { track: track.id, clip: head }, Op::AddClip { track: track.id, clip: tail }]
            })
            .collect();
        let moved = shift(track, &split, at, len);
        ops.extend(split);
        ops.extend(moved);
    }
    ops
}

/// Plays clips at other speeds, `speeds`: the same part of their media, so
/// they get longer or shorter. What starts after one ends moves along on
/// every unlocked track, so the tracks stay in sync; when that is earlier,
/// clips in its way are cut short. None when one would be too short to see.
pub fn retime(project: &Project, speeds: &BTreeMap<ClipId, Speed>) -> Option<Vec<Op>> {
    let changed: Vec<(&Clip, Speed)> = speeds.iter().filter_map(|(&id, &speed)| Some((project.clip(id)?.1, speed))).collect();
    let frame = project.settings.rate.frame();
    let whole = |length: f64| (length / frame.0 as f64).round() as i64 * frame.0;
    let times = |c: &Clip, speed: Speed| f64::from(c.speed.0.abs()) / f64::from(speed.0.abs());
    // The longest the media has enough for.
    let room = |c: &Clip, speed: Speed| {
        if c.speed.0.abs() == speed.0.abs() {
            return c.duration;
        }
        let media = project.media.get(&c.media).map_or(Time::ZERO, |m| m.duration);
        let left = if speed.reversed() { c.source_out() } else { media - c.source_in };
        Time(speed.timeline(left).0.div_euclid(frame.0) * frame.0)
    };

    // Where each start and end goes. Clips that play at the same time, like a
    // picture and its detached sound, share these, so they stay together.
    let mut points: BTreeMap<Time, Vec<(&Clip, Speed)>> = BTreeMap::new();
    for &(c, speed) in &changed {
        points.entry(c.start).or_default().push((c, speed));
        points.entry(c.end()).or_default();
    }
    let mut goes: BTreeMap<Time, Time> = BTreeMap::new();
    let mut playing: Vec<(&Clip, Speed)> = Vec::new();
    // What rounding to whole frames has left over.
    let mut over = 0.0;
    let mut last: Option<(Time, Time)> = None;
    for (&at, starting) in &points {
        let to = match last {
            None => at,
            Some((from, went)) => {
                // The slowest of them needs the most time.
                let by = playing.iter().map(|&(c, speed)| times(c, speed)).fold(0.0, f64::max);
                if playing.is_empty() || by == 1.0 {
                    over = 0.0;
                    went + (at - from)
                } else {
                    let exact = (at - from).0 as f64 * by + over;
                    let ends = playing.iter().filter(|(c, _)| c.end() == at).map(|&(c, speed)| goes[&c.start] + room(c, speed));
                    let to = ends.fold(went + Time(whole(exact)), Time::min).max(went);
                    over = exact - (to - went).0 as f64;
                    to
                }
            }
        };
        goes.insert(at, to);
        last = Some((at, to));
        playing.retain(|(c, _)| c.end() > at);
        playing.extend(starting);
    }

    let mut new: BTreeMap<ClipId, Clip> = BTreeMap::new();
    for &(c, speed) in &changed {
        let (start, span) = (goes[&c.start], goes[&c.end()] - goes[&c.start]);
        let own = if c.speed.0.abs() == speed.0.abs() { c.duration } else { Time(whole(c.duration.0 as f64 * times(c, speed))) };
        // Shorter than its share when a slower one plays at the same time.
        let duration = if (own - span).0.abs() <= frame.0 { span } else { own.min(span) }.min(room(c, speed));
        if duration <= Time::ZERO {
            return None;
        }
        new.insert(c.id, Clip { start, ..c.at_speed(speed, duration) });
    }
    let ends: BTreeMap<Time, Time> = changed.iter().map(|(c, _)| (c.end(), goes[&c.end()] - c.end())).collect();

    let mut ops = Vec::new();
    for track in project.tracks.iter().filter(|t| !t.locked) {
        let mut moved: Vec<(&Clip, Clip)> = Vec::new();
        let mut next = Time(i64::MAX);
        for c in track.clips.iter().rev() {
            let to = new.get(&c.id).cloned().unwrap_or_else(|| {
                let by = ends.range(..=c.start).next_back().map_or(Time::ZERO, |(_, &by)| by);
                Clip { start: c.start + by, ..c.clone() }
            });
            if to.start >= next {
                ops.push(Op::RemoveClip { id: c.id });
                continue;
            }
            let to = if to.end() > next { halves(project, &to, next).0 } else { to };
            next = to.start;
            moved.push((c, to));
        }
        moved.reverse();
        // One that grows over where the next still is waits for it to move.
        let mut waiting: Vec<&(&Clip, Clip)> = Vec::new();
        for (i, pair) in moved.iter().enumerate() {
            waiting.push(pair);
            if moved.get(i + 1).is_some_and(|(n, _)| pair.1.end() > n.start) {
                continue;
            }
            ops.extend(waiting.drain(..).rev().filter(|(c, to)| *c != to).map(|(_, to)| Op::SetClip { track: track.id, clip: to.clone() }));
        }
    }
    Some(ops)
}

/// Holds the frame `clip` shows at `at` for `length`, and then plays on.
/// Everything after moves along; other media playing across it, such as
/// music, goes on through.
pub fn freeze(project: &Project, clip: ClipId, at: Time, length: Time) -> Result<Vec<Op>, EditError> {
    let (track, c) = project.clip(clip).ok_or(EditError::UnknownClip(clip))?;
    let media = project.media.get(&c.media).ok_or(EditError::UnknownMedia(c.media))?;
    if at < c.start || at >= c.end() {
        return Err(EditError::BadRange(clip));
    }
    let frame = project.settings.rate.frame();
    // Backwards, a frame of the timeline shows what comes before its start.
    let shown = if c.speed.reversed() { c.media_at((at + frame).min(c.end())) } else { c.media_at(at) };
    let held = Clip {
        id: ClipId(project.new_id()),
        start: at,
        source_in: shown.min(media.duration - frame).max(Time::ZERO),
        duration: length,
        speed: Speed::FROZEN,
        sound: false,
        level: Level::default(),
        enter: None,
        exit: None,
        keys: Keys::default(),
        ..c.posed(at)
    };
    let (track, media) = (track.id, c.media);
    let mut ops = open_gap(project, at, length, &|other| other.id == clip || other.media == media);
    ops.push(Op::AddClip { track, clip: held });
    Ok(ops)
}

/// Puts `clip` on `track` in place of whatever is there.
pub fn overwrite(project: &Project, track: TrackId, clip: Clip) -> Result<Vec<Op>, EditError> {
    let t = project.track(track).ok_or(EditError::UnknownTrack(track))?;
    let mut ops = clear(project, t, clip.start, clip.end());
    ops.push(Op::AddClip { track, clip });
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
    /// How fast the clips either side play.
    pub speed: Speed,
}

impl Cut {
    /// How long it would be on the timeline.
    fn length(&self) -> Time {
        self.speed.timeline(self.to - self.from)
    }
}

/// Every cut in the project, track by track, in timeline order. Not where
/// clips play backwards, or at different speeds.
pub fn cuts(project: &Project) -> Vec<Cut> {
    let mut out = Vec::new();
    let frame = project.settings.rate.frame();
    // A still or a title has nothing more to it than what shows.
    let still = |c: &Clip| project.is_still(c) || c.speed.frozen() || c.speed.reversed();
    for track in &project.tracks {
        let clips = &track.clips;
        let cut = |at: Time, c: &Clip, from: Time, to: Time| Cut { track: track.id, at, media: c.media, from, to, speed: c.speed };
        if let Some(first) = clips.first()
            && first.start == Time::ZERO
            && first.source_in > Time::ZERO
            && !still(first)
        {
            out.push(cut(Time::ZERO, first, Time::ZERO, first.source_in));
        }
        for pair in clips.windows(2) {
            let (a, b) = (&pair[0], &pair[1]);
            if a.media == b.media && a.speed == b.speed && a.end() == b.start && a.source_out() < b.source_in && !still(a) {
                out.push(cut(b.start, a, a.source_out(), b.source_in));
            }
        }
        if let Some(last) = clips.last()
            && let Some(media) = project.media.get(&last.media)
            && last.source_out() < media.duration
            && !still(last)
        {
            out.push(cut(last.end(), last, last.source_out(), media.duration));
        }
    }
    // Speeds leave slivers behind, too short to show.
    out.retain(|c| c.speed.is_normal() || c.length() >= frame);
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
    let at = cut.at;
    // On the timeline, in whole frames when a speed makes them uneven.
    let offset = cut.speed.timeline(from - cut.from);
    let frame = project.settings.rate.frame();
    let len = cut.speed.timeline(to - from);
    let len = if cut.speed.is_normal() { len } else { Time(len.0.div_euclid(frame.0).max(1) * frame.0) };
    let open = |id: TrackId| project.track(id).is_some_and(|t| !t.locked);
    let here: Vec<Cut> = cuts(project).into_iter().filter(|c| open(c.track) && c.at == at && c.length() >= offset + len).collect();
    let cut_on = |track: &Track| here.iter().find(|c| c.track == track.id);
    let ripple = project.tracks.iter().any(|t| cut_on(t).is_some() && t.clips.iter().any(|c| c.start == at));

    let mut removes = Vec::new();
    let mut shifts = Vec::new();
    let mut places = Vec::new();
    for track in project.tracks.iter().filter(|t| !t.locked) {
        // What this track gets back, if it was cut here too.
        let back = cut_on(track).map(|c| {
            let from = c.from + c.speed.media(offset);
            (c.media, from, from + c.speed.media(len))
        });
        let speed = cut_on(track).map_or(Speed::NORMAL, |c| c.speed);
        let beside = |edge: &dyn Fn(&Clip) -> Time| back.and_then(|(m, _, _)| track.clips.iter().find(|c| c.media == m && edge(c) == at));
        let (before, after) = (beside(&Clip::end), beside(&|c| c.start));
        let sound = before.or(after).is_none_or(|c| c.sound);
        // As loud as the clip it was cut from; that clip's fades stay at its
        // ends.
        let gain = before.or(after).map_or(0.0, |c| c.level.gain);
        let placement = before.or(after).map(|c| c.placement).unwrap_or_default();
        let grade = before.or(after).map(|c| c.grade.clone()).unwrap_or_default();
        let (zooms, mount, cursor) = before.or(after).map(|c| (c.zooms.clone(), c.mount, c.cursor)).unwrap_or_default();
        // The keyframes around it, as that clip has them.
        let keys = match (back, before.or(after)) {
            (Some((_, from, _)), Some(c)) => c.keys.shifted(speed.timeline(c.source_in) - speed.timeline(from)),
            _ => Keys::default(),
        };
        // It joins the clips either side when it reaches them.
        let join_before = before.filter(|b| back.is_some_and(|(_, from, _)| b.source_out() == from));
        let join_after = after
            .filter(|a| a.sound == sound && a.level.gain == gain && a.placement == placement && a.grade == grade && a.zooms == zooms && a.mount == mount && a.cursor == cursor)
            .filter(|a| back.is_some_and(|(_, from, _)| keys.carries_on(&a.keys, speed.timeline(a.source_in) - speed.timeline(from))))
            .filter(|a| {
                let slack = if speed.is_normal() { Time::ZERO } else { speed.media(frame) };
                back.is_some_and(|(_, _, to)| to <= a.source_in && a.source_in - to <= slack)
            });
        for c in track.clips.iter().filter(|_| ripple) {
            if c.start >= at && Some(c.id) != join_after.map(|a| a.id) {
                shifts.push((c.start, Op::SetClip { track: track.id, clip: Clip { start: c.start + len, ..c.clone() } }));
            } else if c.start < at && c.end() > at && track.subtitles.is_none() {
                // Lies across the cut: what follows it moves with the rest.
                let (head, tail) = halves(project, c, at);
                places.push(Op::SetClip { track: track.id, clip: head });
                places.push(Op::AddClip { track: track.id, clip: Clip { start: at + len, ..tail } });
            }
        }
        let Some((media, from, _)) = back else { continue };
        if let Some(a) = join_after {
            removes.push(Op::RemoveClip { id: a.id });
        }
        let duration = len + join_after.map_or(Time::ZERO, |a| a.duration);
        let exit = join_after.map_or(join_before.and_then(|b| b.exit), |a| a.exit);
        places.push(match join_before {
            Some(b) => {
                let level = Level { fade_out: join_after.map_or(b.level.fade_out, |a| a.level.fade_out), ..b.level };
                let duration = b.duration + duration;
                // Rounding must not take it past where the clip after ends.
                let source_in = join_after.map_or(b.source_in, |a| b.source_in.min(a.source_out() - speed.media(duration)).max(Time::ZERO));
                Op::SetClip { track: track.id, clip: Clip { source_in, duration, level, exit, ..b.clone() } }
            }
            None => {
                let level = Level { gain, fade_in: Time::ZERO, fade_out: join_after.map_or(Time::ZERO, |a| a.level.fade_out) };
                // Before the clip after, it's that clip that must not move.
                let source_in = join_after.map_or(from, |a| a.source_out() - speed.media(duration));
                let clip = Clip { id: ClipId(project.new_id()), media, start: at, source_in, duration, sound, level, placement, grade, cut_out: None, zooms, mount, cursor, title: None, card: None, scene: None, enter: join_after.and_then(|a| a.enter), exit, speed, keys, spoken: None, cue: None };
                Op::AddClip { track: track.id, clip }
            }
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
    let has_audio = project.has_sound(c);
    if track.kind != TrackKind::Video || !c.sound || !has_audio || target.kind != TrackKind::Audio {
        return Err(EditError::WrongTrackKind { clip, track: audio_track });
    }
    // Sound only fades: there is no picture to wipe or push.
    let fade = |t: Option<Transition>| t.map(|t| Transition { kind: if t.kind == TransitionKind::Dip { t.kind } else { TransitionKind::Dissolve }, ..t });
    let heard = |p: Prop| p == Prop::Gain;
    let sound = Clip { id: ClipId(project.new_id()), sound: true, enter: fade(c.enter), exit: fade(c.exit), keys: c.keys.only(heard), zooms: Vec::new(), mount: None, cursor: Default::default(), ..c.clone() };
    Ok(vec![
        Op::SetClip { track: track.id, clip: Clip { sound: false, keys: c.keys.only(|p| !heard(p)), ..c.clone() } },
        Op::AddClip { track: audio_track, clip: sound },
    ])
}

/// How long a clip of a still or a title can be trimmed to: a day.
const LONGEST_STILL: Time = Time(24 * 3600 * super::time::FLICKS_PER_SECOND);

/// Which end of a clip a trim moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Edge {
    Start,
    End,
}

/// From when until when `c` would play if all of its media showed, on the
/// timeline. None for what has no more to it than what shows.
fn all_of(project: &Project, c: &Clip) -> Result<Option<(Time, Time)>, EditError> {
    if project.is_still(c) || c.speed.frozen() {
        return Ok(None);
    }
    let media = project.media.get(&c.media).ok_or(EditError::UnknownMedia(c.media))?.duration;
    Ok(Some(if c.speed.reversed() {
        (c.end() - c.speed.timeline(media - c.source_in), c.start + c.speed.timeline(c.source_out()))
    } else {
        (c.start - c.speed.timeline(c.source_in), c.start + c.speed.timeline(media - c.source_in))
    }))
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
    let more = all_of(project, c)?;
    let prev_end = ci.checked_sub(1).map_or(Time::ZERO, |i| track.clips[i].end());
    let next_start = track.clips.get(ci + 1).map(|n| n.start);
    let (lo, hi) = match edge {
        Edge::Start => (more.map_or(prev_end, |(first, _)| first.max(prev_end)), c.end() - min_length),
        Edge::End => {
            let media_end = more.map_or(c.start + LONGEST_STILL, |(_, last)| last);
            (c.start + min_length, next_start.map_or(media_end, |n| n.min(media_end)))
        }
    };
    if lo > hi {
        return Err(EditError::BadRange(clip));
    }
    let to = to.clamp(lo, hi);
    let new = match edge {
        Edge::Start => c.with_start(to),
        Edge::End => c.with_end(to),
    };
    Ok((new != *c).then_some(Op::SetClip { track: track.id, clip: new }))
}

/// Has clips show what comes `by` later in their media, or earlier when it is
/// negative, without moving them. They go by the same, so a picture and its
/// sound stay together, and stop where one of them has no more. None when one
/// has only what it shows, as a still does.
pub fn slip(project: &Project, clips: &[ClipId], by: Time) -> Result<Option<Vec<Op>>, EditError> {
    let mut found = Vec::new();
    let (mut least, mut most) = (Time(i64::MIN), Time(i64::MAX));
    for &id in clips {
        let (track, c) = project.clip(id).ok_or(EditError::UnknownClip(id))?;
        let Some((first, last)) = all_of(project, c)? else { return Ok(None) };
        (least, most) = (least.max(first - c.start), most.min(last - c.end()));
        found.push((track.id, c));
    }
    // Rounding can leave one a flick past the end of its media.
    let by = by.clamp(least.min(Time::ZERO), most.max(Time::ZERO));
    let slipped = |c: &Clip| {
        let media = if c.speed.reversed() { -c.speed.media(by) } else { c.speed.media(by) };
        let last = project.media.get(&c.media).map_or(Time::ZERO, |m| m.duration - c.speed.media(c.duration));
        Clip { source_in: (c.source_in + media).min(last).max(Time::ZERO), ..c.clone() }
    };
    Ok(Some(found.into_iter().map(|(track, c)| (track, c, slipped(c))).filter(|(_, c, new)| *c != new).map(|(track, _, clip)| Op::SetClip { track, clip }).collect()))
}

/// Moves the cut between `clip` and the one that follows right on to timeline
/// time `to`: one gets longer as the other gets shorter, and nothing else
/// moves. It stops where either has no more media, and `min_length` short of
/// their other ends. None when no clip follows right on.
pub fn roll(project: &Project, clip: ClipId, to: Time, min_length: Time) -> Result<Option<Vec<Op>>, EditError> {
    let (track, a) = project.clip(clip).ok_or(EditError::UnknownClip(clip))?;
    let Some(b) = track.clips.iter().find(|c| c.start == a.end()) else { return Ok(None) };
    let least = all_of(project, b)?.map_or(Time::ZERO, |(first, _)| first).max(a.start + min_length);
    let most = all_of(project, a)?.map_or(a.start + LONGEST_STILL, |(_, last)| last).min(b.end() - min_length);
    if least > most {
        return Err(EditError::BadRange(clip));
    }
    let to = to.clamp(least, most);
    if to == a.end() {
        return Ok(Some(Vec::new()));
    }
    let set = |clip| Op::SetClip { track: track.id, clip };
    let mut ops = vec![set(a.with_end(to)), set(b.with_start(to))];
    // The one that gets shorter makes room first.
    if to > a.end() {
        ops.reverse();
    }
    Ok(Some(ops))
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
