//! Thumbnails: the picture people see before they play a video. One is a
//! timeline of its own, as a short is, on which everything lasts the whole of
//! it and nothing moves: each track holds one layer. So all that places,
//! colours and words clips works on it, and [`settle`] keeps it that way.

use super::framing::Framing;
use super::model::{Clip, ClipId, CutOut, EditError, Media, MediaId, Op, Project, Settings, Short, ShortId, Track, TrackId, TrackKind};
use super::session::{Edit, SessionError, snap};
use super::speed::Speed;
use super::time::Time;

/// What YouTube asks for, pixels.
pub const SIZE: (u32, u32) = (1280, 720);

/// How long everything on it lasts, seconds.
pub(super) const LENGTH: f64 = 5.0;

/// The moment that is the picture, seconds: cards have come on by then and
/// aren't going off yet.
pub const MOMENT: f64 = 2.5;

/// A thumbnail to make.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Source {
    /// Seconds: of `media`'s own time when there is one, or else on the open
    /// timeline.
    pub at: Option<f64>,
    pub media: Option<MediaId>,
    /// A thumbnail to start from a copy of.
    pub like: Option<ShortId>,
}

/// Adds a thumbnail and opens it. With nothing in the picture at the moment
/// asked for it is blank.
pub(super) fn make(project: &Project, name: Option<&str>, source: Source) -> Result<Vec<Op>, SessionError> {
    if source.at.is_some_and(|t| !t.is_finite() || !(0.0..=1e6).contains(&t)) {
        return Err(SessionError::Nothing("times must be seconds from 0"));
    }
    let settings = Settings { width: SIZE.0, height: SIZE.1, chosen: true, ..project.full_settings().clone() };
    let of = match source.like {
        Some(id) => Some(project.short(id).filter(|s| s.thumbnail).ok_or(EditError::UnknownShort(id))?),
        None => None,
    };
    let mut layers: Vec<Track> = match (of, source.media) {
        (Some(short), _) => if project.on == Some(short.id) { &project.tracks } else { &short.tracks }.clone(),
        (None, Some(id)) => {
            let media = project.media.get(&id).ok_or(EditError::UnknownMedia(id))?;
            if !media.has_video {
                return Err(SessionError::Nothing("that file has no picture"));
            }
            let clip = footage(project, media, Time::from_secs_f64(source.at.unwrap_or(media.duration.as_secs_f64() / 2.0)));
            vec![layer(project, 1, Framing::CENTRE.of(project, &clip, &settings))]
        }
        (None, None) => source.at.map(|at| shown_at(project, Time::from_secs_f64(at), &settings)).unwrap_or_default(),
    };
    if layers.is_empty() {
        layers.push(Track::new(TrackId(0), TrackKind::Video, "V1"));
    }
    for track in &mut layers {
        track.id = TrackId(project.new_id());
        for clip in &mut track.clips {
            *clip = Clip { id: ClipId(project.new_id()), cue: None, ..whole(project, clip, None) };
        }
    }
    let taken = |name: &str| project.shorts.iter().any(|s| s.name == name);
    let base = of.map_or("Thumbnail", |s| s.name.trim_end_matches(|c: char| c.is_ascii_digit()).trim_end());
    let name = name.map(str::trim).filter(|n| !n.is_empty()).map_or_else(
        || std::iter::once(base.to_string()).chain((2..).map(|n| format!("{base} {n}"))).find(|n| !taken(n)).expect("there are more numbers than thumbnails"),
        str::to_string,
    );
    let id = ShortId(project.new_id());
    let short = Short { id, name, thumbnail: true, settings, tracks: layers };
    Ok(vec![Op::AddShort { index: project.shorts.len(), short }, Op::Open { short: Some(id) }])
}

fn layer(project: &Project, number: usize, clip: Clip) -> Track {
    Track { clips: vec![clip], ..Track::new(TrackId(project.new_id()), TrackKind::Video, format!("V{number}")) }
}

/// `media` as a clip that holds the frame at `at`.
fn footage(project: &Project, media: &Media, at: Time) -> Clip {
    Clip {
        id: ClipId(project.new_id()),
        media: media.id,
        start: Time::ZERO,
        source_in: held(project, media, at),
        duration: snap(LENGTH, project.settings.rate),
        sound: false,
        level: Default::default(),
        placement: Default::default(),
        grade: Default::default(),
        cut_out: None,
        zooms: Vec::new(),
        mount: None,
        cursor: Default::default(),
        title: None,
        card: None,
        scene: None,
        enter: None,
        exit: None,
        speed: if media.still { Speed::default() } else { Speed::FROZEN },
        keys: Default::default(),
        spoken: None,
        cue: None,
    }
}

/// The nearest to `at` that `media` has a frame.
fn held(project: &Project, media: &Media, at: Time) -> Time {
    if media.still { Time::ZERO } else { at.min(media.duration - project.settings.rate.frame()).max(Time::ZERO) }
}

/// The footage in the open timeline's picture at `at`, a layer each, top
/// first. In a frame of another shape its places mean nothing, so there it is
/// the lowest alone, filling this one.
fn shown_at(project: &Project, at: Time, frame: &Settings) -> Vec<Track> {
    let clips = project.tracks.iter().filter(|t| t.kind == TrackKind::Video && !t.hidden).filter_map(|t| t.clip_at(at));
    let mut shown: Vec<Clip> = clips
        .filter(|c| !c.is_drawn())
        .filter_map(|c| {
            let media = project.media.get(&c.media)?;
            let posed = c.posed(at);
            Some(Clip { placement: posed.placement, grade: posed.grade, cut_out: project.cut_out(c).copied(), zooms: c.zooms.clone(), mount: c.mount, cursor: c.cursor, ..footage(project, media, c.media_at(at)) })
        })
        .collect();
    let shape = |s: &Settings| f64::from(s.width) / f64::from(s.height);
    if (shape(&project.settings) - shape(frame)).abs() > 0.01 {
        shown = shown.pop().map(|c| Framing::CENTRE.of(project, &c, frame)).into_iter().collect();
    }
    let count = shown.len();
    shown.into_iter().enumerate().map(|(i, c)| layer(project, count - i, c)).collect()
}

/// `clip` as a layer of a thumbnail: there throughout, silent and still. What
/// moves is held half way, or with `at`, where it is then.
fn whole(project: &Project, clip: &Clip, at: Option<Time>) -> Clip {
    let at = at.unwrap_or(clip.start + Time(clip.duration.0 / 2));
    let media = project.media.get(&clip.media).filter(|m| !m.still && !clip.is_drawn());
    let (source_in, speed) = match media {
        Some(m) => (held(project, m, clip.media_at(at)), Speed::FROZEN),
        None => (clip.source_in, clip.speed),
    };
    Clip {
        start: Time::ZERO,
        source_in,
        duration: snap(LENGTH, project.settings.rate),
        speed,
        sound: false,
        enter: None,
        exit: None,
        keys: Default::default(),
        spoken: None,
        ..clip.posed(at)
    }
}

/// `ops`, worked out for `edit`, with what they put on the open thumbnail
/// made layers of it.
pub(super) fn settle(project: &Project, edit: &Edit, ops: Vec<Op>) -> Result<Vec<Op>, SessionError> {
    if project.on_thumbnail() && timed(edit) {
        return Err(SessionError::Nothing("a thumbnail is a single picture, so that can't be done to it"));
    }
    // Laid down from a moment of a file, it holds that moment.
    layered(project, ops, matches!(edit, Edit::Overlay { from: Some(_), .. }))
}

/// As [`settle`], for `ops` of any origin. `from_start` holds what is new
/// where it starts instead of half way.
pub(super) fn layered(project: &Project, mut ops: Vec<Op>, from_start: bool) -> Result<Vec<Op>, SessionError> {
    if !project.on_thumbnail() || ops.is_empty() || ops.iter().any(|op| matches!(op, Op::Open { .. })) {
        return Ok(ops);
    }
    let mut after = project.clone();
    after.apply_all(ops.clone())?;
    let mut silent = false;
    let mut settled = Vec::new();
    let videos = after.tracks.iter().filter(|t| t.kind == TrackKind::Video).count();
    let filled = after.tracks.iter().filter(|t| t.kind == TrackKind::Video && !t.clips.is_empty()).count();
    let mut kept_empty = filled > 0;
    // From the bottom, so what is added above leaves the places below.
    for (index, track) in after.tracks.iter().enumerate().rev() {
        if track.kind == TrackKind::Audio {
            silent |= !track.clips.is_empty();
            settled.push(Op::RemoveTrack { id: track.id });
            continue;
        }
        let Some((first, rest)) = track.clips.split_first() else {
            // One stays to put the first layer on.
            if videos > 1 && kept_empty {
                settled.push(Op::RemoveTrack { id: track.id });
            }
            kept_empty = true;
            continue;
        };
        let as_layer = |c: &Clip| whole(&after, c, from_start.then_some(c.start));
        settled.extend(rest.iter().map(|c| Op::RemoveClip { id: c.id }));
        let new = as_layer(first);
        if new != *first {
            settled.push(Op::SetClip { track: track.id, clip: new });
        }
        for c in rest {
            settled.push(Op::AddTrack { index, track: Track { name: track.name.clone(), ..layer(project, 1, as_layer(c)) } });
        }
    }
    if silent && !ops.iter().any(|op| matches!(op, Op::AddClip { track, .. } if after.track(*track).is_some_and(|t| t.kind == TrackKind::Video))) {
        return Err(SessionError::Nothing("a thumbnail has no sound"));
    }
    ops.extend(settled);
    Ok(ops)
}

/// Whether `edit` is about time, which a thumbnail has none of, or about
/// what it always is.
fn timed(edit: &Edit) -> bool {
    matches!(
        edit,
        Edit::Split { .. }
            | Edit::Trim { .. }
            | Edit::Roll { .. }
            | Edit::Slip { .. }
            | Edit::Nudge { .. }
            | Edit::Move { .. }
            | Edit::Freeze { .. }
            | Edit::Restore { .. }
            | Edit::DetachSound { .. }
            | Edit::SetSpeed { .. }
            | Edit::SetTransition { .. }
            | Edit::Key { .. }
            | Edit::MoveKeys { .. }
            | Edit::Animate { .. }
            | Edit::Follow { .. }
            | Edit::AddTrack { .. }
            | Edit::RemoveTrack { .. }
            | Edit::AddMarker { .. }
            | Edit::Subtitles { .. }
            | Edit::SetFormat { .. }
    )
}

/// Has a clip that holds a frame of a video hold the one at `at`, seconds of
/// the video's own time. On a thumbnail so do the others that held the same
/// one, so a subject put in front stays with the picture it is from.
pub(super) fn pick_frame(project: &Project, clip: ClipId, at: f64) -> Result<Vec<Op>, SessionError> {
    if !at.is_finite() {
        return Err(SessionError::Nothing("times must be seconds from 0"));
    }
    let (track, c) = project.clip(clip).ok_or(EditError::UnknownClip(clip))?;
    let media = project.media.get(&c.media).filter(|m| c.speed.frozen() && !m.still);
    let media = media.ok_or(SessionError::Nothing("that doesn't hold a frame of a video"))?;
    let source_in = held(project, media, Time::from_secs_f64(at.clamp(0.0, 1e6)));
    if source_in == c.source_in {
        return Ok(Vec::new());
    }
    let same = |other: &Clip| other.id == c.id || (project.on_thumbnail() && other.media == c.media && other.source_in == c.source_in && other.speed == c.speed);
    // The one asked for first, so when it is locked that is what is said.
    let others = project.tracks.iter().filter(|t| t.id != track.id && !t.locked).flat_map(|t| t.clips.iter().map(move |c| (t.id, c)));
    let all = std::iter::once((track.id, c)).chain(others.filter(|(_, other)| same(other)));
    Ok(all.map(|(track, c)| Op::SetClip { track, clip: Clip { source_in, ..c.clone() } }).collect())
}

/// Puts the subject of the layer `clip` in front of everything: cut out of a
/// copy of it, or, already cut out, by moving it there.
pub(super) fn in_front(project: &Project, clip: ClipId) -> Result<Vec<Op>, SessionError> {
    if !project.on_thumbnail() {
        return Err(SessionError::Nothing("only a thumbnail's layers can be put in front"));
    }
    let (track, c) = project.clip(clip).ok_or(EditError::UnknownClip(clip))?;
    if !project.can_cut_out(c) {
        return Err(SessionError::Nothing("only an image or a held frame can be cut out"));
    }
    if c.cut_out.is_some() {
        return move_track(project, track.id, 0);
    }
    let copy = Clip { id: ClipId(project.new_id()), cut_out: Some(CutOut::default()), ..c.clone() };
    let number = project.tracks.len() + 1;
    Ok(vec![Op::AddTrack { index: 0, track: layer(project, number, copy) }])
}

/// Puts a track, with all on it, at `index` from the top.
pub(super) fn move_track(project: &Project, id: TrackId, index: usize) -> Result<Vec<Op>, SessionError> {
    let from = project.tracks.iter().position(|t| t.id == id).ok_or(EditError::UnknownTrack(id))?;
    let index = index.min(project.tracks.len() - 1);
    Ok(if from == index { Vec::new() } else { vec![Op::RemoveTrack { id }, Op::AddTrack { index, track: project.tracks[from].clone() }] })
}
