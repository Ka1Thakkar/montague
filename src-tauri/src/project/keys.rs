//! Keyframes: values of a clip that change as it plays.

use std::collections::BTreeMap;

use rmcp::schemars::{self, JsonSchema};
use serde::{Deserialize, Serialize};

use super::grade::Grade;
use super::model::{Clip, Level, Placement, TrackKind};
use super::time::{FLICKS_PER_SECOND, Time};

/// What of a clip can change as it plays, each in the units it has there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Prop {
    X,
    Y,
    Scale,
    Rotation,
    Opacity,
    CropLeft,
    CropTop,
    CropRight,
    CropBottom,
    Exposure,
    Contrast,
    Highlights,
    Shadows,
    Temperature,
    Tint,
    Saturation,
    /// The volume, in decibels.
    Gain,
}

impl Prop {
    pub const PICTURE: [Prop; 9] =
        [Prop::X, Prop::Y, Prop::Scale, Prop::Rotation, Prop::Opacity, Prop::CropLeft, Prop::CropTop, Prop::CropRight, Prop::CropBottom];
    pub const COLOUR: [Prop; 7] = [Prop::Exposure, Prop::Contrast, Prop::Highlights, Prop::Shadows, Prop::Temperature, Prop::Tint, Prop::Saturation];

    fn slot(self, c: &mut Clip) -> &mut f64 {
        let (p, g) = (&mut c.placement, &mut c.grade);
        match self {
            Prop::X => &mut p.x,
            Prop::Y => &mut p.y,
            Prop::Scale => &mut p.scale,
            Prop::Rotation => &mut p.rotation,
            Prop::Opacity => &mut p.opacity,
            Prop::CropLeft => &mut p.crop.left,
            Prop::CropTop => &mut p.crop.top,
            Prop::CropRight => &mut p.crop.right,
            Prop::CropBottom => &mut p.crop.bottom,
            Prop::Exposure => &mut g.exposure,
            Prop::Contrast => &mut g.contrast,
            Prop::Highlights => &mut g.highlights,
            Prop::Shadows => &mut g.shadows,
            Prop::Temperature => &mut g.temperature,
            Prop::Tint => &mut g.tint,
            Prop::Saturation => &mut g.saturation,
            Prop::Gain => &mut c.level.gain,
        }
    }

    /// The least and most a keyframe can hold.
    fn range(self) -> (f64, f64) {
        match self {
            Prop::X | Prop::Y => (-Placement::FARTHEST, Placement::FARTHEST),
            Prop::Scale => (Placement::SMALLEST, Placement::LARGEST),
            // Ten times round, either way.
            Prop::Rotation => (-3600.0, 3600.0),
            Prop::Opacity => (0.0, 1.0),
            Prop::CropLeft | Prop::CropTop | Prop::CropRight | Prop::CropBottom => (0.0, Placement::MOST_CROPPED),
            Prop::Exposure => (-Grade::MOST_STOPS, Grade::MOST_STOPS),
            Prop::Gain => (Level::SILENT, Level::LOUDEST),
            _ => (-1.0, 1.0),
        }
    }

    /// The nearest value a keyframe can hold. Expects a finite number.
    pub fn fit(self, value: f64) -> f64 {
        let (least, most) = self.range();
        value.clamp(least, most)
    }

    /// Whether `c`, on a track of this kind, has this to change. Its sound is
    /// for the caller to look into.
    pub(super) fn suits(self, kind: TrackKind, c: &Clip) -> bool {
        match self {
            Prop::Gain => c.sound,
            _ if Prop::PICTURE.contains(&self) => kind == TrackKind::Video,
            // Titles and cards have colours of their own.
            _ => kind == TrackKind::Video && !c.is_drawn(),
        }
    }
}

/// How a value goes from one keyframe to the next.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Ease {
    /// Sets off and arrives gently.
    #[default]
    Smooth,
    /// At one speed.
    Linear,
    /// Sets off gently.
    In,
    /// Arrives gently.
    Out,
    /// Stays, and jumps when the next one comes.
    Hold,
}

impl Ease {
    /// How far it has got, `t` of the way through the time.
    pub fn at(self, t: f64) -> f64 {
        match self {
            Ease::Smooth => t * t * (3.0 - 2.0 * t),
            Ease::Linear => t,
            Ease::In => t * t,
            Ease::Out => t * (2.0 - t),
            Ease::Hold => 0.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Key {
    /// From the clip's start, on the timeline. Before it, or past the clip's
    /// end, where that part was cut off.
    pub at: Time,
    pub value: f64,
    /// How it goes on from here.
    #[serde(default)]
    pub ease: Ease,
}

/// A clip's keyframes, in order, for each thing that changes. The clip's own
/// value of those counts for nothing.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Keys(BTreeMap<Prop, Vec<Key>>);

/// How far from a clip's start a keyframe can be.
const FARTHEST: Time = Time(2_000_000 * FLICKS_PER_SECOND);

impl Keys {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn of(&self, prop: Prop) -> &[Key] {
        self.0.get(&prop).map_or(&[], Vec::as_slice)
    }

    pub fn has(&self, prop: Prop) -> bool {
        self.0.contains_key(&prop)
    }

    pub fn iter(&self) -> impl Iterator<Item = (Prop, &[Key])> {
        self.0.iter().map(|(&p, keys)| (p, keys.as_slice()))
    }

    /// What `prop` is `at` this long after the clip's start: before the first
    /// keyframe what that says, and after the last what that does.
    pub fn value(&self, prop: Prop, at: Time) -> Option<f64> {
        let keys = self.of(prop);
        let next = keys.partition_point(|k| k.at <= at);
        let Some(from) = next.checked_sub(1).map(|i| keys[i]) else { return keys.first().map(|k| k.value) };
        let Some(to) = keys.get(next) else { return Some(from.value) };
        let through = (at - from.at).0 as f64 / (to.at - from.at).0 as f64;
        Some(from.value + (to.value - from.value) * from.ease.at(through))
    }

    /// Puts a keyframe at `at`, or changes the one within `near` of it.
    pub(super) fn set(&mut self, prop: Prop, at: Time, value: f64, near: Time) {
        let keys = self.0.entry(prop).or_default();
        match keys.iter_mut().find(|k| (k.at - at).0.abs() < near.0) {
            Some(key) => key.value = value,
            None => {
                let i = keys.partition_point(|k| k.at < at);
                // Part way from one to the next, it carries on the same way.
                let ease = i.checked_sub(1).map_or_else(Ease::default, |p| keys[p].ease);
                keys.insert(i, Key { at, value, ease });
            }
        }
    }

    /// Replaces all of `prop`'s, or with none, takes them off.
    pub(super) fn replace(&mut self, prop: Prop, keys: Vec<Key>) {
        if keys.is_empty() {
            self.0.remove(&prop);
        } else {
            self.0.insert(prop, keys);
        }
    }

    /// Changes each prop's keyframes, leaving out those `f` has nothing for.
    fn map(&self, f: impl Fn(&Key) -> Option<Key>) -> Self {
        let mapped = self.0.iter().map(|(&p, keys)| (p, keys.iter().filter_map(&f).collect::<Vec<_>>()));
        Self(mapped.filter(|(_, keys)| !keys.is_empty()).collect())
    }

    /// Those of `props` only.
    pub(super) fn only(&self, props: impl Fn(Prop) -> bool) -> Self {
        Self(self.0.iter().filter(|(p, _)| props(**p)).map(|(p, keys)| (*p, keys.clone())).collect())
    }

    /// All of them `by` later.
    pub(super) fn shifted(&self, by: Time) -> Self {
        self.map(|k| Some(Key { at: k.at + by, ..*k }))
    }

    /// For a clip that plays at `to` instead of `from`, thousandths of normal
    /// speed: at the same moments of its media.
    pub(super) fn at_speed(&self, from: u32, to: u32) -> Self {
        if from == to || from == 0 || to == 0 {
            return self.clone();
        }
        let at = |t: Time| Time((i128::from(t.0) * i128::from(from)).div_euclid(i128::from(to)).clamp(i128::from(-FARTHEST.0), i128::from(FARTHEST.0)) as i64);
        let mut keys = self.map(|k| Some(Key { at: at(k.at), ..*k }));
        // Sped up a lot, two can end up in one place.
        keys.0.values_mut().for_each(|keys| keys.dedup_by_key(|k| k.at));
        keys
    }

    /// Whether `other` has the same, `by` later, give or take rounding.
    pub(super) fn carries_on(&self, other: &Self, by: Time) -> bool {
        let same = |a: &Key, b: &Key| (b.at + by - a.at).0.abs() <= 2 && a.value == b.value && a.ease == b.ease;
        self.0.len() == other.0.len()
            && self.0.iter().zip(&other.0).all(|((p, a), (q, b))| p == q && a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b)))
    }

    /// The keyframes at `from`, within `near` of it, at `to` instead, in
    /// place of any there.
    pub(super) fn moved(&self, from: Time, to: Time, near: Time) -> Self {
        let is_at = |k: &Key, t: Time| (k.at - t).0.abs() < near.0;
        let mut keys = self.clone();
        for list in keys.0.values_mut() {
            let Some(i) = list.iter().position(|k| is_at(k, from)) else { continue };
            let moving = list.remove(i);
            list.retain(|k| !is_at(k, to));
            list.insert(list.partition_point(|k| k.at < to), Key { at: to, ..moving });
        }
        keys
    }

    /// The keyframes within `near` of `at` going on as `ease` has it.
    pub(super) fn eased(&self, at: Time, ease: Ease, near: Time) -> Self {
        self.map(|k| Some(if (k.at - at).0.abs() < near.0 { Key { ease, ..*k } } else { *k }))
    }

    pub(super) fn valid(&self) -> bool {
        self.0.iter().all(|(p, keys)| {
            !keys.is_empty()
                && keys.iter().all(|k| k.value.is_finite() && p.fit(k.value) == k.value && k.at >= -FARTHEST && k.at <= FARTHEST)
                && keys.windows(2).all(|w| w[0].at < w[1].at)
        })
    }
}

impl Clip {
    /// The clip as its keyframes have it at timeline time `t`.
    pub fn posed(&self, t: Time) -> Clip {
        let mut clip = self.clone();
        if self.keys.is_empty() {
            return clip;
        }
        for (prop, _) in self.keys.iter() {
            if let Some(value) = self.keys.value(prop, t - self.start) {
                *prop.slot(&mut clip) = value;
            }
        }
        clip.placement = clip.placement.clamped();
        clip.grade = clip.grade.clamped();
        clip
    }

    /// The clip with `values` set. Things with keyframes get one at `at`,
    /// from the clip's start; with no `at`, they stop changing.
    pub(super) fn with_values(&self, values: &[(Prop, f64)], at: Option<Time>, near: Time) -> Clip {
        let mut clip = self.clone();
        for &(prop, value) in values {
            match at {
                Some(at) if clip.keys.has(prop) => clip.keys.set(prop, at, prop.fit(value), near),
                _ => {
                    clip.keys.replace(prop, Vec::new());
                    *prop.slot(&mut clip) = value;
                }
            }
        }
        clip
    }

    /// The clip with a keyframe at `at` for each of `props`, saying what they
    /// are then.
    pub(super) fn keyed(&self, props: &[Prop], at: Time, near: Time) -> Clip {
        let mut posed = self.posed(self.start + at);
        let mut clip = self.clone();
        for &prop in props {
            // Not `posed`, which has turns brought back to under half of one.
            let value = self.keys.value(prop, at).unwrap_or_else(|| *prop.slot(&mut posed));
            clip.keys.set(prop, at, value, near);
        }
        clip
    }

    /// The clip without the keyframes for `props` at `at`, or with `all`,
    /// without any for them. What has none left stays as it is then.
    pub(super) fn unkeyed(&self, props: &[Prop], at: Time, near: Time, all: bool) -> Clip {
        let mut posed = self.posed(self.start + at);
        let mut clip = self.clone();
        for &prop in props.iter().filter(|p| self.keys.has(**p)) {
            let left: Vec<Key> = self.keys.of(prop).iter().filter(|k| !all && (k.at - at).0.abs() >= near.0).copied().collect();
            if left.is_empty() {
                *prop.slot(&mut clip) = *prop.slot(&mut posed);
            }
            clip.keys.replace(prop, left);
        }
        clip
    }
}
