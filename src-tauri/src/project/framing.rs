//! Fitting footage to a frame of another shape, and copying parts of the full
//! video to a short.

use serde::{Deserialize, Serialize};

use super::edit;
use super::keys::Prop;
use super::model::{Clip, ClipId, Level, Placement, Project, Settings, Track, TrackId, TrackKind};
use super::time::Time;

/// How a clip's picture sits in a frame of another shape.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "as", rename_all = "camelCase")]
pub enum Framing {
    /// It covers the frame, which shows the part of it around `x` and `y`,
    /// from 0 to 1 across and down the picture, as near as that can be.
    Fill {
        #[serde(default = "middle")]
        x: f64,
        #[serde(default = "middle")]
        y: f64,
    },
    /// All of it, over a blurred copy.
    Whole,
}

fn middle() -> f64 {
    0.5
}

impl Framing {
    pub const CENTRE: Self = Self::Fill { x: 0.5, y: 0.5 };

    pub fn is_finite(self) -> bool {
        match self {
            Self::Fill { x, y } => x.is_finite() && y.is_finite(),
            Self::Whole => true,
        }
    }

    /// `clip` framed like this, in place of how it was placed. It stays as
    /// see-through as it was.
    pub(super) fn of(self, project: &Project, clip: &Clip, frame: &Settings) -> Clip {
        let (picture, frame) = shapes(project, clip, frame);
        let own = Placement { opacity: clip.placement.opacity, ..Placement::default() };
        let placement = match self {
            Self::Whole => Placement { backdrop: true, ..own },
            Self::Fill { x, y } => {
                let filling = Placement { scale: (picture / frame).max(frame / picture), ..own }.clamped();
                let (width, height) = filling.size(picture, frame);
                // No further than its edge being the frame's.
                let off = |at: f64, size: f64| {
                    let most = ((size - 1.0) / 2.0).max(0.0);
                    ((0.5 - at) * size).clamp(-most, most)
                };
                Placement { x: off(x, width), y: off(y, height), ..filling }
            }
        };
        let keys = clip.keys.only(|p| p == Prop::Opacity || !Prop::PICTURE.contains(&p));
        // One that fills the frame leaves nothing for a background.
        let mount = clip.mount.filter(|_| self == Self::Whole);
        Clip { placement, keys, mount, ..clip.clone() }
    }
}

/// The shapes of the clip's picture and of the frame, width over height.
pub(super) fn shapes(project: &Project, clip: &Clip, frame: &Settings) -> (f64, f64) {
    let shape = |s: &Settings| f64::from(s.width) / f64::from(s.height);
    (project.media.get(&clip.media).and_then(|m| m.aspect).unwrap_or_else(|| shape(&project.settings)), shape(frame))
}

/// What the tracks of `project` have in `ranges`, one after another, on new
/// tracks for a short with the settings `frame`. Subtitles and scenes are left
/// out, as both are made for a frame of one shape, and so is where things were
/// placed in the full video's.
pub(super) fn copied(project: &Project, ranges: &[(Time, Time)], frame: &Settings) -> Vec<Track> {
    let mut tracks = Vec::new();
    let main = |kind| edit::main_track(project, kind).map(|t| t.id);
    let (picture, sound) = (main(TrackKind::Video), main(TrackKind::Audio));
    let lowest = project.tracks.iter().rfind(|t| t.kind == TrackKind::Video && t.subtitles.is_none()).map(|t| t.id);
    for track in project.tracks.iter().filter(|t| t.subtitles.is_none()) {
        let mut clips = Vec::new();
        let mut to = Time::ZERO;
        for &(from, end) in ranges {
            for (i, c) in track.clips.iter().enumerate().filter(|(_, c)| c.scene.is_none() && c.start < end && c.end() > from) {
                let c = part(track, i, from, end).unwrap_or_else(|| c.clone());
                let c = Clip { id: ClipId(project.new_id()), start: to + (c.start - from), ..c };
                clips.push(if track.kind == TrackKind::Video { reframed(project, c, frame, Some(track.id) == lowest) } else { c });
            }
            to += end - from;
        }
        // The empty ones to put things on, and no others.
        if !clips.is_empty() || Some(track.id) == picture || Some(track.id) == sound {
            tracks.push(Track { id: TrackId(project.new_id()), locked: false, clips, ..track.clone() });
        }
    }
    tracks
}

/// What of the clip at `i` of `track` is between `from` and `end`, if not all
/// of it. How it comes on or goes off stays with the end it is at, unless that
/// was from or to a clip that isn't there now.
fn part(track: &Track, i: usize, from: Time, end: Time) -> Option<Clip> {
    let c = &track.clips[i];
    let follows = i.checked_sub(1).is_some_and(|p| track.clips[p].end() == c.start);
    let (starts, ends) = (c.start < from, c.end() > end);
    let alone = c.start == from && follows && c.enter.is_some();
    if !starts && !ends && !alone {
        return None;
    }
    let mut c = c.clone();
    if ends {
        c = Clip { level: Level { fade_out: Time::ZERO, ..c.level }, exit: None, ..c.with_end(end) };
    }
    if starts {
        c = Clip { level: Level { fade_in: Time::ZERO, ..c.level }, enter: None, ..c.with_start(from) };
    }
    if alone {
        c.enter = None;
    }
    Some(c)
}

/// `clip` placed for a frame of another shape. `main` when it is on the
/// lowest video track.
fn reframed(project: &Project, clip: Clip, frame: &Settings, main: bool) -> Clip {
    if clip.is_drawn() {
        let keys = clip.keys.only(|p| p == Prop::Opacity || !Prop::PICTURE.contains(&p));
        // A card has a place of its own in each shape, and a title is as high
        // up as it was, in the middle.
        let y = if clip.title.is_some() { clip.posed(clip.start).placement.y } else { 0.0 };
        let placement = Placement { y, opacity: clip.placement.opacity, ..Placement::default() };
        return Clip { placement, keys, ..clip };
    }
    let shape = f64::from(project.settings.width) / f64::from(project.settings.height);
    let picture = project.media.get(&clip.media).and_then(|m| m.aspect).unwrap_or(shape);
    let placed = Placement { opacity: 1.0, ..clip.posed(clip.start).placement };
    // One laid over a part of the picture, such as a logo, stays that.
    if main || placed.covers(picture, shape) { Framing::CENTRE.of(project, &clip, frame) } else { clip }
}
