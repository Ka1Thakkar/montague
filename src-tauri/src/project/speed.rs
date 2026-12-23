//! How fast a clip plays its media: backwards, or not moving at all, too.

use serde::{Deserialize, Serialize};

use super::model::Clip;
use super::time::Time;

/// In thousandths of normal speed, so splitting and trimming stay exact.
/// Negative plays backwards, and 0 holds one frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Speed(pub i32);

impl Default for Speed {
    fn default() -> Self {
        Self::NORMAL
    }
}

impl Speed {
    pub const NORMAL: Self = Self(1000);
    pub const FROZEN: Self = Self(0);
    pub const SLOWEST: f64 = 0.1;
    pub const FASTEST: f64 = 10.0;

    /// The nearest allowed to `times` normal speed, either way.
    pub fn new(times: f64, reversed: bool) -> Self {
        let speed = (times.abs().clamp(Self::SLOWEST, Self::FASTEST) * 1000.0).round() as i32;
        Self(if reversed { -speed } else { speed })
    }

    pub(super) fn valid(self) -> bool {
        self == Self::FROZEN || (100..=10_000).contains(&self.0.unsigned_abs())
    }

    pub fn is_normal(&self) -> bool {
        *self == Self::NORMAL
    }

    pub fn reversed(self) -> bool {
        self.0 < 0
    }

    pub fn frozen(self) -> bool {
        self.0 == 0
    }

    /// Times normal speed, negative backwards.
    pub fn factor(self) -> f64 {
        f64::from(self.0) / 1000.0
    }

    /// How much media plays in `length` of the timeline.
    pub fn media(self, length: Time) -> Time {
        self.checked_media(length).unwrap_or(Time(i64::MAX))
    }

    pub(super) fn checked_media(self, length: Time) -> Option<Time> {
        let media = (i128::from(length.0) * i128::from(self.0.unsigned_abs())).div_euclid(1000);
        i64::try_from(media).ok().map(Time)
    }

    /// How long the timeline takes to play `media`; for ever when frozen.
    pub fn timeline(self, media: Time) -> Time {
        if self.frozen() {
            return Time(i64::MAX);
        }
        let length = (i128::from(media.0) * 1000).div_euclid(i128::from(self.0.unsigned_abs()));
        Time(i64::try_from(length).unwrap_or(i64::MAX))
    }
}

impl Clip {
    /// Where the media it plays ends, in the media: it plays from here back
    /// to `source_in` when reversed.
    pub fn source_out(&self) -> Time {
        self.source_in + self.speed.media(self.duration)
    }

    /// Where in the media it is at timeline time `t`, which may be outside
    /// the clip: what it would show if it went on.
    pub fn media_at(&self, t: Time) -> Time {
        let by = self.speed.media(t - self.start);
        if self.speed.reversed() { self.source_out() - by } else { self.source_in + by }
    }

    /// When it shows media time `m`, if it does.
    pub fn shows_at(&self, m: Time) -> Option<Time> {
        if m < self.source_in || m >= self.source_out() {
            return None;
        }
        let into = if self.speed.reversed() { self.source_out() - m } else { m - self.source_in };
        Some(self.start + self.speed.timeline(into).min(self.duration - Time(1)))
    }

    /// Whether `next` plays on from exactly where this one stops, as the two
    /// halves of a split do.
    pub fn runs_into(&self, next: &Clip) -> bool {
        let (out, into) = if self.speed.reversed() { (self.source_in, next.source_out()) } else { (self.source_out(), next.source_in) };
        // Halves can round to a flick or two apart.
        let slack = if self.speed.is_normal() { 0 } else { 2 };
        self.media == next.media && self.speed == next.speed && (out - into).0.abs() <= slack
    }

    /// The clip at another speed, for `duration`, from the same moment of its
    /// media: its end, when that is backwards.
    pub(super) fn at_speed(&self, speed: Speed, duration: Time) -> Clip {
        let source_in = if speed.reversed() { (self.source_out() - speed.media(duration)).max(Time::ZERO) } else { self.source_in };
        let keys = self.keys.at_speed(self.speed.0.unsigned_abs(), speed.0.unsigned_abs());
        Clip { speed, duration, source_in, keys, ..self.clone() }
    }

    /// The clip starting at `to` instead, playing the same from there on.
    pub(super) fn with_start(&self, to: Time) -> Clip {
        let duration = self.end() - to;
        let source_in = if self.speed.reversed() { self.source_in } else { (self.source_out() - self.speed.media(duration)).max(Time::ZERO) };
        Clip { start: to, duration, source_in, keys: self.keys.shifted(self.start - to), ..self.clone() }
    }

    /// The clip ending at `to` instead, playing the same until then.
    pub(super) fn with_end(&self, to: Time) -> Clip {
        let duration = to - self.start;
        let source_in = if self.speed.reversed() { (self.source_out() - self.speed.media(duration)).max(Time::ZERO) } else { self.source_in };
        Clip { duration, source_in, ..self.clone() }
    }
}
