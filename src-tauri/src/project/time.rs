//! Exact time for the model. Times are integer flicks (1/705,600,000 s), a
//! unit chosen so every common frame rate, including the NTSC `/1001` rates,
//! and every common audio sample rate is a whole number of ticks. Edits never
//! accumulate float error, and frame and sample boundaries are exact.

use std::fmt;
use std::ops::{Add, AddAssign, Neg, Sub, SubAssign};

use serde::{Deserialize, Serialize};

pub const FLICKS_PER_SECOND: i64 = 705_600_000;

/// A point or a length on a timeline, in flicks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Time(pub i64);

impl Time {
    pub const ZERO: Time = Time(0);

    pub fn from_secs_f64(secs: f64) -> Time {
        Time((secs * FLICKS_PER_SECOND as f64).round() as i64)
    }

    pub fn as_secs_f64(self) -> f64 {
        self.0 as f64 / FLICKS_PER_SECOND as f64
    }

    pub fn from_frames(frames: i64, rate: Rate) -> Time {
        Time(frames * rate.frame().0)
    }

    /// Index of the frame on screen at this time (floor).
    pub fn frames(self, rate: Rate) -> i64 {
        self.0.div_euclid(rate.frame().0)
    }

    /// `None` unless one sample is a whole number of flicks (true of every
    /// common rate, and required of a project's sample rate).
    pub fn from_samples(samples: i64, sample_rate: u32) -> Option<Time> {
        let rate = i64::from(sample_rate);
        (rate > 0 && FLICKS_PER_SECOND % rate == 0).then(|| Time(samples * (FLICKS_PER_SECOND / rate)))
    }

    pub fn checked_add(self, rhs: Time) -> Option<Time> {
        self.0.checked_add(rhs.0).map(Time)
    }
}

impl Add for Time {
    type Output = Time;
    fn add(self, rhs: Time) -> Time {
        Time(self.0 + rhs.0)
    }
}

impl Sub for Time {
    type Output = Time;
    fn sub(self, rhs: Time) -> Time {
        Time(self.0 - rhs.0)
    }
}

impl AddAssign for Time {
    fn add_assign(&mut self, rhs: Time) {
        self.0 += rhs.0;
    }
}

impl SubAssign for Time {
    fn sub_assign(&mut self, rhs: Time) {
        self.0 -= rhs.0;
    }
}

impl Neg for Time {
    type Output = Time;
    fn neg(self) -> Time {
        Time(-self.0)
    }
}

impl fmt::Display for Time {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:.4}s", self.as_secs_f64())
    }
}

/// A frame rate, `num / den` frames per second (30000/1001 for 29.97).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Rate {
    pub num: u32,
    pub den: u32,
}

impl Rate {
    /// `None` unless one frame is a whole number of flicks.
    pub fn new(num: u32, den: u32) -> Option<Rate> {
        let rate = Rate { num, den };
        rate.is_exact().then_some(rate)
    }

    pub fn is_exact(self) -> bool {
        self.num > 0 && self.den > 0 && (FLICKS_PER_SECOND * i64::from(self.den)) % i64::from(self.num) == 0
    }

    /// Length of one frame.
    pub fn frame(self) -> Time {
        Time(FLICKS_PER_SECOND * i64::from(self.den) / i64::from(self.num))
    }

    pub fn fps(self) -> f64 {
        f64::from(self.num) / f64::from(self.den)
    }

    /// The exact rate closest to a measured one (as FFmpeg reports it),
    /// snapping to the standard rates.
    pub fn from_fps(fps: f64) -> Rate {
        const STANDARD: [(u32, u32); 11] = [
            (24000, 1001),
            (24, 1),
            (25, 1),
            (30000, 1001),
            (30, 1),
            (48, 1),
            (50, 1),
            (60000, 1001),
            (60, 1),
            (100, 1),
            (120, 1),
        ];
        STANDARD
            .iter()
            .map(|&(num, den)| Rate { num, den })
            .min_by(|a, b| (a.fps() - fps).abs().total_cmp(&(b.fps() - fps).abs()))
            .expect("non-empty")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_rates_are_whole_flicks() {
        for (num, den) in [(24000, 1001), (24, 1), (25, 1), (30000, 1001), (30, 1), (50, 1), (60000, 1001), (60, 1)] {
            assert!(Rate::new(num, den).is_some(), "{num}/{den}");
        }
        for sr in [8000, 16000, 22050, 44100, 48000, 88200, 96000, 192000] {
            assert_eq!(FLICKS_PER_SECOND % i64::from(sr), 0, "{sr} Hz");
        }
    }

    #[test]
    fn frames_roundtrip_exactly() {
        let rate = Rate::new(30000, 1001).unwrap();
        for n in [0, 1, 29, 30, 1798, 107_892] {
            let t = Time::from_frames(n, rate);
            assert_eq!(t.frames(rate), n);
            assert_eq!((t + Time(1)).frames(rate), n);
            assert_eq!((t - Time(1)).frames(rate), n - 1);
        }
    }

    #[test]
    fn measured_rates_snap_to_standard_ones() {
        assert_eq!(Rate::from_fps(29.97002997), Rate { num: 30000, den: 1001 });
        assert_eq!(Rate::from_fps(25.0), Rate { num: 25, den: 1 });
        assert_eq!(Rate::from_fps(59.94), Rate { num: 60000, den: 1001 });
    }
}
