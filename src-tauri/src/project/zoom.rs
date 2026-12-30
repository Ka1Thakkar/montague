//! Moving in on a part of the picture for a while, as on what is clicked in a
//! recording of the screen, and setting the picture on a background.
//!
//! When a zoom is on is in the media's own time, so it stays with what it is
//! on however the clip is cut, slipped or sped up.

use serde::{Deserialize, Serialize};

use super::model::{Clip, MediaId, Placement, Project};
use super::time::Time;
use super::title::Color;

/// One move in on the picture and back out.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Zoom {
    /// When it sets off and when it is back out, in the media.
    pub from: Time,
    pub to: Time,
    /// How many times larger the picture gets.
    pub by: f64,
    /// What it is on, from 0 to 1 across and down the picture.
    #[serde(default = "middle")]
    pub x: f64,
    #[serde(default = "middle")]
    pub y: f64,
    /// Go with the pointer instead, where that is known.
    #[serde(default)]
    pub follow: bool,
}

fn middle() -> f64 {
    0.5
}

impl Zoom {
    pub const LEAST: f64 = 1.1;
    pub const MOST: f64 = 5.0;
    /// How long moving in takes, and moving out, in seconds of the timeline.
    pub const MOVE: f64 = 0.9;

    /// The nearest that is allowed, but for its times. Expects finite numbers.
    pub fn clamped(self) -> Self {
        Self { by: self.by.clamp(Self::LEAST, Self::MOST), x: self.x.clamp(0.0, 1.0), y: self.y.clamp(0.0, 1.0), ..self }
    }

    pub fn is_finite(&self) -> bool {
        [self.by, self.x, self.y].iter().all(|v| v.is_finite())
    }

    /// How far in it is at media time `at`, from 0 to 1, played at `speed`
    /// times normal.
    fn progress(&self, at: f64, speed: f64) -> f64 {
        let (from, to) = (self.from.as_secs_f64(), self.to.as_secs_f64());
        let speed = if speed == 0.0 { 1.0 } else { speed.abs() };
        let moving = (Self::MOVE * speed).min((to - from) / 2.0);
        let t = ((at - from).min(to - at) / moving).clamp(0.0, 1.0);
        // Sets off and arrives gently.
        t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
    }
}

/// Whether `zooms` can be a clip's: in order, and none over another.
pub(super) fn valid(zooms: &[Zoom]) -> bool {
    zooms.iter().all(|z| z.from >= Time::ZERO && z.from < z.to && z.is_finite() && z.clamped() == *z) && zooms.windows(2).all(|w| w[0].to <= w[1].from)
}

/// `zooms` in order, each starting no sooner than the one before it ends.
/// Any with nothing left of it goes.
pub fn settled(zooms: &[Zoom]) -> Vec<Zoom> {
    let mut zooms: Vec<Zoom> = zooms.iter().map(|z| Zoom { from: z.from.max(Time::ZERO), ..z.clamped() }).collect();
    zooms.sort_by_key(|z| z.from);
    let mut out: Vec<Zoom> = Vec::new();
    for z in zooms {
        let from = out.last().map_or(z.from, |last| z.from.max(last.to));
        if from < z.to {
            out.push(Zoom { from, ..z });
        }
    }
    out
}

/// What a picture is set on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Ground {
    /// Whatever is on the tracks below.
    #[default]
    None,
    /// From one colour at the top left to another at the bottom right.
    Blend { from: Color, to: Color },
    /// A still image, filling the frame.
    Picture { media: MediaId },
}

/// The picture made smaller and set on something, with round corners and a
/// shadow.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Mount {
    pub ground: Ground,
    /// What is left free around it, as a part of the frame on each side.
    pub space: f64,
    /// How round its corners are, as a part of its height.
    pub corners: f64,
    /// How dark its shadow is; 0 for none.
    pub shadow: f64,
}

impl Default for Mount {
    fn default() -> Self {
        let ground = Ground::Blend { from: Color::new(0x40, 0x30, 0x4f, 255), to: Color::new(0xb4, 0x62, 0x3f, 255) };
        Self { ground, space: 0.06, corners: 0.025, shadow: 0.5 }
    }
}

impl Mount {
    pub const MOST_SPACE: f64 = 0.4;
    pub const ROUNDEST: f64 = 0.5;

    /// The nearest that is allowed. Expects finite numbers.
    pub fn clamped(self) -> Self {
        // A background is there all over.
        let solid = |c: Color| Color { a: 255, ..c };
        let ground = match self.ground {
            Ground::Blend { from, to } => Ground::Blend { from: solid(from), to: solid(to) },
            other => other,
        };
        Self { ground, space: self.space.clamp(0.0, Self::MOST_SPACE), corners: self.corners.clamp(0.0, Self::ROUNDEST), shadow: self.shadow.clamp(0.0, 1.0) }
    }

    pub fn is_finite(&self) -> bool {
        [self.space, self.corners, self.shadow].iter().all(|v| v.is_finite())
    }

    pub(super) fn valid(&self) -> bool {
        self.is_finite() && self.clamped() == *self
    }

    /// The image it is set on.
    pub fn picture(&self) -> Option<MediaId> {
        match self.ground {
            Ground::Picture { media } => Some(media),
            _ => None,
        }
    }

    pub fn map_media(self, f: impl Fn(MediaId) -> MediaId) -> Self {
        match self.ground {
            Ground::Picture { media } => Self { ground: Ground::Picture { media: f(media) }, ..self },
            _ => self,
        }
    }
}

/// Changes to a [`Mount`]. What is left out stays as it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MountChange {
    pub ground: Option<Ground>,
    pub space: Option<f64>,
    pub corners: Option<f64>,
    pub shadow: Option<f64>,
}

impl MountChange {
    pub fn of(&self, m: Mount) -> Mount {
        Mount { ground: self.ground.unwrap_or(m.ground), space: self.space.unwrap_or(m.space), corners: self.corners.unwrap_or(m.corners), shadow: self.shadow.unwrap_or(m.shadow) }
    }

    /// Whether `other` changes the same things, to whatever values.
    pub fn same_fields(&self, other: &Self) -> bool {
        let given = |c: &Self| [c.ground.is_some(), c.space.is_some(), c.corners.is_some(), c.shadow.is_some()];
        given(self) == given(other)
    }
}

impl Project {
    /// Whether `clip` can be zoomed in on and set on a background: its
    /// picture is from a file.
    pub fn can_mount(&self, clip: &Clip) -> bool {
        !clip.is_drawn() && self.media.get(&clip.media).is_some_and(|m| m.has_video)
    }
}

/// How far in `clip` is at media time `at` (seconds), and on what: the times
/// larger it is, how much of the way there, and the place in the picture.
/// `pointer` says where the pointer was then, for a zoom that follows it.
pub fn zoomed_at(clip: &Clip, at: f64, pointer: impl FnOnce(f64) -> Option<(f64, f64)>) -> Option<(f64, f64, (f64, f64))> {
    let zoom = clip.zooms.iter().find(|z| z.from.as_secs_f64() <= at && at < z.to.as_secs_f64())?;
    let on = zoom.progress(at, clip.speed.factor());
    if on <= 0.0 {
        return None;
    }
    let place = if zoom.follow { pointer(at) } else { None }.unwrap_or((zoom.x, zoom.y));
    Some((1.0 + (zoom.by - 1.0) * on, on, place))
}

/// Where a picture placed at `p` is drawn when it is zoomed `(times, on,
/// place)` in, as from [`zoomed_at`]. A picture that has grown past the frame
/// keeps covering it, and one that hasn't keeps to its own place.
pub fn moved_in(p: Placement, picture: f64, frame: f64, (times, on, place): (f64, f64, (f64, f64))) -> Placement {
    let (w, h) = p.size(picture, frame);
    if p.rotation != 0.0 {
        // In frame heights, where both ways are alike.
        let (sin, cos) = p.rotation.to_radians().sin_cos();
        let (w, h) = (w * frame, h);
        let (dx, dy) = (-p.x * frame, -p.y);
        let rest = (0.5 + (dx * cos + dy * sin) / w, 0.5 + (dy * cos - dx * sin) / h);
        let (fx, fy) = ((rest.0 + (place.0 - rest.0) * on - 0.5) * w * times, (rest.1 + (place.1 - rest.1) * on - 0.5) * h * times);
        return Placement { x: -(fx * cos - fy * sin) / frame, y: -(fx * sin + fy * cos), scale: p.scale * times, ..p };
    }
    let along = |at: f64, size: f64, place: f64, before: f64, after: f64| {
        // Of what a crop leaves: how large it is, and how far its middle is
        // from the whole picture's.
        let (part, off) = (size * (1.0 - before - after), size * (before - after) / 2.0);
        let own = at + off;
        let now = part * times;
        // Only once it covers the frame is there anywhere to go: the way there
        // is made from then until it is all the way in.
        let (least, all) = (part.max(1.0), if on > 0.0 { part * (1.0 + (times - 1.0) / on) } else { part });
        let gone = if now > least { ((now - least) / (all - least)).min(1.0) } else { 0.0 };
        let there = ((0.5 - place) * size + off) * times;
        // What it was off the frame's middle by, it still can be at first.
        let most = ((now - 1.0).abs() / 2.0).max(own.abs() * (1.0 - on));
        let middle = (own + (there - own) * gone).clamp(-most, most);
        middle - off * times
    };
    Placement { x: along(p.x, w, place.0, p.crop.left, p.crop.right), y: along(p.y, h, place.1, p.crop.top, p.crop.bottom), scale: p.scale * times, ..p }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::Crop;

    const WIDE: f64 = 16.0 / 9.0;

    fn zoom(from: f64, to: f64) -> Zoom {
        Zoom { from: Time::from_secs_f64(from), to: Time::from_secs_f64(to), by: 2.0, x: 0.8, y: 0.3, follow: false }
    }

    /// The left and right edges of what shows of the picture, or its top and
    /// bottom.
    fn edges(p: Placement, picture: f64) -> [(f64, f64); 2] {
        let (w, h) = p.size(picture, WIDE);
        [(p.x + w * (p.crop.left - 0.5), p.x + w * (0.5 - p.crop.right)), (p.y + h * (p.crop.top - 0.5), p.y + h * (0.5 - p.crop.bottom))]
    }

    #[test]
    fn it_moves_in_and_out_gently_and_is_all_the_way_in_between() {
        let z = zoom(2.0, 6.0);
        assert_eq!((z.progress(2.0, 1.0), z.progress(4.0, 1.0), z.progress(6.0, 1.0)), (0.0, 1.0, 0.0));
        assert!((z.progress(2.45, 1.0) - 0.5).abs() < 1e-9 && (z.progress(5.55, 1.0) - 0.5).abs() < 1e-9);
        assert!((z.progress(2.9, 2.0) - 0.5).abs() < 1e-9, "as long to watch at twice the speed");
        assert!(zoom(2.0, 2.4).progress(2.2, 1.0) > 0.999, "a short one still gets there");
    }

    #[test]
    fn a_picture_that_fills_the_frame_always_does() {
        for i in 0..=100 {
            let on = f64::from(i) / 100.0;
            for place in [(0.0, 0.0), (0.8, 0.3), (1.0, 1.0)] {
                let p = moved_in(Placement::default(), WIDE, WIDE, (1.0 + on, on, place));
                for (from, to) in edges(p, WIDE) {
                    assert!(from <= -0.5 + 1e-9 && to >= 0.5 - 1e-9, "{on} {place:?} {from} {to}");
                }
            }
        }
        let p = moved_in(Placement::default(), WIDE, WIDE, (2.0, 1.0, (0.6, 0.45)));
        assert!((p.x + 0.2).abs() < 1e-9 && (p.y - 0.1).abs() < 1e-9 && p.scale == 2.0, "what it is on is in the middle");
    }

    #[test]
    fn it_never_jumps() {
        let cropped = Placement { scale: 0.7, x: 0.1, y: -0.05, crop: Crop { left: 0.2, top: 0.0, right: 0.0, bottom: 0.1 }, ..Placement::default() };
        let mounted = Placement { scale: 0.88, ..Placement::default() };
        let turned = Placement { rotation: 10.0, x: 0.1, ..Placement::default() };
        for rest in [Placement::default(), mounted, cropped, turned] {
            let mut last = rest;
            for i in 1..=2000 {
                let on = f64::from(i) / 2000.0;
                let p = moved_in(rest, WIDE, WIDE, (1.0 + on, on, (0.9, 0.2)));
                assert!((p.x - last.x).abs() < 0.01 && (p.y - last.y).abs() < 0.01, "{rest:?} at {on}: {last:?} to {p:?}");
                last = p;
            }
        }
    }

    #[test]
    fn a_small_picture_grows_where_it_is() {
        let small = Placement { scale: 0.3, x: 0.3, y: 0.3, ..Placement::default() };
        let p = moved_in(small, WIDE, WIDE, (1.2, 1.0, (0.0, 0.0)));
        assert!((p.x - 0.3).abs() < 1e-9 && (p.y - 0.3).abs() < 1e-9);
        let p = moved_in(small, WIDE, WIDE, (2.0, 1.0, (0.0, 0.0)));
        assert!((p.x - 0.2).abs() < 1e-9, "no further than the frame's edge");
    }

    #[test]
    fn zooms_are_put_in_order_and_kept_apart() {
        let made = settled(&[zoom(5.0, 8.0), zoom(1.0, 6.0), zoom(2.0, 3.0), Zoom { by: 40.0, x: 3.0, ..zoom(9.0, 10.0) }]);
        assert_eq!(made.iter().map(|z| (z.from.as_secs_f64(), z.to.as_secs_f64())).collect::<Vec<_>>(), [(1.0, 6.0), (6.0, 8.0), (9.0, 10.0)]);
        assert_eq!((made[2].by, made[2].x), (Zoom::MOST, 1.0));
        assert!(valid(&made) && !valid(&[zoom(5.0, 8.0), zoom(1.0, 6.0)]) && !valid(&[zoom(3.0, 3.0)]));
    }
}
