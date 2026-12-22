//! Transitions: how a clip comes on or goes off, instead of just starting or
//! stopping. One between two clips that meet belongs to the second, and
//! reaches as far into each: past their ends, into what was cut off them.
//! One where nothing meets the clip stays inside it.

use serde::{Deserialize, Serialize};

use super::model::{Clip, Track};
use super::time::{FLICKS_PER_SECOND, Time};
use super::title::Color;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TransitionKind {
    /// One picture fades into the other.
    Dissolve,
    /// Fades to a colour, then from it.
    Dip,
    /// An edge crosses the frame, with the new picture behind it.
    Wipe,
    /// The new picture pushes the old one out.
    Push,
}

/// The way a wipe's edge or a push moves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Direction {
    #[default]
    Left,
    Right,
    Up,
    Down,
}

/// Sound fades along with every kind: from one clip's to the other's, or for
/// a dip, out and then in.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Transition {
    pub kind: TransitionKind,
    /// How long it takes, where the clips are long enough: it never takes
    /// more than half of one.
    pub length: Time,
    #[serde(default)]
    pub direction: Direction,
    /// What a dip fades through.
    #[serde(default = "black")]
    pub color: Color,
}

fn black() -> Color {
    Color::BLACK
}

impl Transition {
    pub const LONGEST: Time = Time(30 * FLICKS_PER_SECOND);

    pub(super) fn valid(&self) -> bool {
        self.length > Time::ZERO && self.length <= Self::LONGEST
    }
}

/// A clip coming on or going off, from one timeline time to another.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Passage {
    pub transition: Transition,
    pub from: Time,
    pub to: Time,
    /// Coming on, rather than going off.
    pub entering: bool,
    /// Another clip goes off as this one comes on, or the other way round.
    pub across: bool,
}

impl Passage {
    /// How far through it is at `t`, from 0 to 1.
    pub fn progress(&self, t: Time) -> f64 {
        ((t - self.from).0 as f64 / (self.to - self.from).0 as f64).clamp(0.0, 1.0)
    }
}

impl Track {
    /// How the clip at `i` comes on, if not all at once.
    pub fn entering(&self, i: usize) -> Option<Passage> {
        let c = &self.clips[i];
        let transition = c.enter?;
        let before = i.checked_sub(1).map(|p| &self.clips[p]).filter(|p| p.end() == c.start);
        let half = |c: &Clip| Time(c.duration.0 / 2);
        let (from, to) = match before {
            Some(before) => {
                let reach = Time(transition.length.0 / 2).min(half(before)).min(half(c));
                (c.start - reach, c.start + reach)
            }
            None => (c.start, c.start + transition.length.min(half(c))),
        };
        (from < to).then_some(Passage { transition, from, to, entering: true, across: before.is_some() })
    }

    /// How the clip at `i` goes off, if not all at once. Where another
    /// follows right on, how that one comes on decides, if it says.
    pub fn leaving(&self, i: usize) -> Option<Passage> {
        let c = &self.clips[i];
        if self.clips.get(i + 1).is_some_and(|next| next.start == c.end() && next.enter.is_some()) {
            return self.entering(i + 1).map(|p| Passage { entering: false, ..p });
        }
        let transition = c.exit?;
        let from = c.end() - transition.length.min(Time(c.duration.0 / 2));
        (from < c.end()).then_some(Passage { transition, from, to: c.end(), entering: false, across: false })
    }

    /// From when until when the clip at `i` is seen and heard: longer than
    /// the clip where it mixes with the one before or after it.
    pub fn shown(&self, i: usize) -> (Time, Time) {
        let mixes = |p: &Passage| p.across && p.transition.kind != TransitionKind::Dip;
        let c = &self.clips[i];
        (
            self.entering(i).filter(mixes).map_or(c.start, |p| p.from),
            self.leaving(i).filter(mixes).map_or(c.end(), |p| p.to),
        )
    }

    /// The clips to show at `t`, and the transition each is in, if any. Two
    /// when one is turning into the other, the new one first.
    pub fn showing_at(&self, t: Time) -> Vec<(&Clip, Option<Passage>)> {
        // A transition only reaches into the clips either side of it.
        let after = self.clips.partition_point(|c| c.start <= t);
        (after.saturating_sub(2)..(after + 1).min(self.clips.len()))
            .rev()
            .filter(|&i| {
                let (from, to) = self.shown(i);
                from <= t && t < to
            })
            .map(|i| {
                let now = |p: &Passage| p.from <= t && t < p.to;
                (&self.clips[i], self.entering(i).filter(now).or_else(|| self.leaving(i).filter(now)))
            })
            .collect()
    }
}
