//! How loud sound is to people, as broadcasters and video sites measure it
//! (ITU-R BS.1770: LUFS), its true peaks, and keeping those under a ceiling.

use std::collections::VecDeque;
use std::f64::consts::PI;

/// Loudness is measured over blocks this long, each starting a quarter of one
/// after the last.
const BLOCK_SECS: f64 = 0.4;
const STEPS: usize = 4;
/// Blocks quieter than this are left out, LUFS.
const SILENCE: f64 = -70.0;
/// Then those this much quieter than the rest, so pauses don't count.
const PAUSES: f64 = -10.0;

#[derive(Clone, Copy)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
}

impl Biquad {
    /// The two filters that weigh frequencies as ears do: more of what is
    /// high, and less of what is very low.
    fn weighting(rate: f64) -> [Biquad; 2] {
        let (k, q) = ((PI * 1681.974450955533 / rate).tan(), 0.7071752369554196);
        let high = 10f64.powf(3.999843853973347 / 20.0);
        let middle = high.powf(0.4996667741545416);
        let a0 = 1.0 + k / q + k * k;
        let shelf = Biquad {
            b: [(high + middle * k / q + k * k) / a0, 2.0 * (k * k - high) / a0, (high - middle * k / q + k * k) / a0],
            a: [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0],
        };
        let (k, q) = ((PI * 38.13547087602444 / rate).tan(), 0.5003270373238773);
        let a0 = 1.0 + k / q + k * k;
        let low_cut = Biquad { b: [1.0, -2.0, 1.0], a: [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0] };
        [shelf, low_cut]
    }

    fn run(&self, state: &mut [f64; 2], x: f64) -> f64 {
        let y = self.b[0] * x + state[0];
        state[0] = self.b[1] * x - self.a[0] * y + state[1];
        state[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

/// Measures the loudness and peak of interleaved sound, mono or stereo.
pub struct Meter {
    filters: [Biquad; 2],
    /// Each channel's.
    states: Vec<[[f64; 2]; 2]>,
    peaks: Peaks,
    peak: f64,
    /// Frames in a quarter of a block, and so far in this one.
    step: usize,
    frames: usize,
    power: f64,
    /// The power of each quarter, the channels' added up.
    steps: Vec<f64>,
}

impl Meter {
    pub fn new(rate: u32, channels: u16) -> Self {
        Self {
            filters: Biquad::weighting(f64::from(rate)),
            states: vec![Default::default(); usize::from(channels)],
            peaks: Peaks::new(usize::from(channels)),
            peak: 0.0,
            step: (f64::from(rate) * BLOCK_SECS / STEPS as f64).round() as usize,
            frames: 0,
            power: 0.0,
            steps: Vec::new(),
        }
    }

    pub fn push(&mut self, sound: &[f32]) {
        for frame in sound.chunks_exact(self.states.len()) {
            self.peak = self.peak.max(self.peaks.push(frame));
            for (state, s) in self.states.iter_mut().zip(frame) {
                let mut y = f64::from(*s);
                for (filter, state) in self.filters.iter().zip(state) {
                    y = filter.run(state, y);
                }
                self.power += y * y;
            }
            self.frames += 1;
            if self.frames == self.step {
                self.steps.push(self.power / self.step as f64);
                (self.frames, self.power) = (0, 0.0);
            }
        }
    }

    /// The whole's loudness in LUFS; `None` when it is silent, or shorter
    /// than a block.
    pub fn loudness(&self) -> Option<f64> {
        let lufs = |power: f64| -0.691 + 10.0 * power.log10();
        let blocks: Vec<f64> = self.steps.windows(STEPS).map(|w| w.iter().sum::<f64>() / STEPS as f64).collect();
        let mean_over = |gate: f64| {
            let (sum, n) = blocks.iter().filter(|p| lufs(**p) > gate).fold((0.0, 0u32), |(sum, n), p| (sum + p, n + 1));
            (n > 0).then(|| lufs(sum / f64::from(n)))
        };
        mean_over((mean_over(SILENCE)? + PAUSES).max(SILENCE))
    }

    /// The highest peak, 1 being full scale, and what lies between samples
    /// counted.
    pub fn peak(&self) -> f64 {
        self.peak
    }
}

/// Points worked out between one sample and the next.
const BETWEEN: usize = 3;
/// Samples each is worked out from.
const TAPS: usize = 12;
/// How many samples behind the newest the peaks found are.
const BEHIND: usize = TAPS / 2 - 1;

/// Finds peaks as they are once played, between the samples too.
struct Peaks {
    taps: [[f64; TAPS]; BETWEEN],
    /// Each channel's last samples, oldest first.
    last: Vec<[f64; TAPS]>,
}

impl Peaks {
    fn new(channels: usize) -> Self {
        let mut taps = [[0.0; TAPS]; BETWEEN];
        for (i, taps) in taps.iter_mut().enumerate() {
            let at = BEHIND as f64 + (i + 1) as f64 / (BETWEEN + 1) as f64;
            for (n, tap) in taps.iter_mut().enumerate() {
                let x = n as f64 - at;
                *tap = (PI * x).sin() / (PI * x) * (0.5 + 0.5 * (PI * x / (TAPS / 2) as f64).cos());
            }
            // A steady level comes out as it is.
            let sum: f64 = taps.iter().sum();
            taps.iter_mut().for_each(|t| *t /= sum);
        }
        Self { taps, last: vec![[0.0; TAPS]; channels] }
    }

    /// Takes a frame, and gives the highest peak of any channel at the one
    /// [`BEHIND`] it or since the one before that.
    fn push(&mut self, frame: &[f32]) -> f64 {
        let mut peak: f64 = 0.0;
        for (last, s) in self.last.iter_mut().zip(frame) {
            last.rotate_left(1);
            last[TAPS - 1] = f64::from(*s);
            peak = peak.max(last[TAPS - 1 - BEHIND].abs());
            for taps in &self.taps {
                peak = peak.max(taps.iter().zip(last.iter()).map(|(t, s)| t * s).sum::<f64>().abs());
            }
        }
        peak
    }
}

/// How long before a peak the limiter starts turning down, seconds.
const AHEAD_SECS: f64 = 0.005;
/// How quickly it comes back, seconds.
const RECOVER_SECS: f64 = 0.1;

/// Turns sound down around peaks over a ceiling, smoothly enough not to be
/// heard.
pub struct Limiter {
    ceiling: f64,
    channels: usize,
    peaks: Peaks,
    ahead: usize,
    recover: f64,
    /// Frames not given out yet.
    held: VecDeque<f32>,
    /// Frames taken.
    taken: usize,
    /// The gains needed lately that are lower than all after them, and when.
    needed: VecDeque<(usize, f64)>,
    gain: f64,
    /// The last [`Limiter::ahead`] gains, which are averaged.
    gains: VecDeque<f64>,
    sum: f64,
}

impl Limiter {
    /// Keeps true peaks under `ceiling`, 1 being full scale.
    pub fn new(ceiling: f64, rate: u32, channels: u16) -> Self {
        let ahead = (AHEAD_SECS * f64::from(rate)).round() as usize;
        Self {
            ceiling,
            channels: usize::from(channels),
            peaks: Peaks::new(usize::from(channels)),
            ahead,
            recover: 1.0 - (-1.0 / (RECOVER_SECS * f64::from(rate))).exp(),
            held: VecDeque::new(),
            taken: 0,
            needed: VecDeque::new(),
            gain: 1.0,
            gains: std::iter::repeat_n(1.0, ahead).collect(),
            sum: ahead as f64,
        }
    }

    /// Takes `sound` and appends what is ready to `out`: as much, but
    /// [`Limiter::delay`] frames behind.
    pub fn push(&mut self, sound: &[f32], out: &mut Vec<f32>) {
        for frame in sound.chunks_exact(self.channels) {
            let needed = (self.ceiling / self.peaks.push(frame)).min(1.0);
            while self.needed.back().is_some_and(|(_, g)| *g >= needed) {
                self.needed.pop_back();
            }
            self.needed.push_back((self.taken, needed));
            // One more than is averaged, as a peak can lie on either side of
            // the frame it is found at.
            while self.needed.front().is_some_and(|(at, _)| at + self.ahead < self.taken) {
                self.needed.pop_front();
            }
            let lowest = self.needed.front().map_or(1.0, |(_, g)| *g);
            self.gain = (self.gain + (1.0 - self.gain) * self.recover).min(lowest);
            self.gains.push_back(self.gain);
            self.sum += self.gain - self.gains.pop_front().unwrap_or(1.0);
            self.held.extend(frame);
            self.taken += 1;
            if self.taken > self.delay() {
                let gain = (self.sum / self.ahead as f64) as f32;
                out.extend(self.held.drain(..self.channels).map(|s| s * gain));
            }
        }
    }

    /// How far behind what it gives out is, frames.
    fn delay(&self) -> usize {
        self.ahead + BEHIND
    }

    /// Appends what is still held. Nothing can be pushed after.
    pub fn finish(&mut self, out: &mut Vec<f32>) {
        let rest = self.held.len();
        let silence = vec![0.0; self.delay() * self.channels];
        let start = out.len();
        self.push(&silence, out);
        out.truncate(start + rest);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    fn sine(hz: f64, peak: f64, secs: f64, phase: f64) -> Vec<f32> {
        let at = |i: usize| (peak * (2.0 * PI * hz * i as f64 / f64::from(RATE) + phase).sin()) as f32;
        (0..(secs * f64::from(RATE)) as usize).flat_map(|i| [at(i); 2]).collect()
    }

    fn measure(sound: &[f32]) -> Meter {
        let mut meter = Meter::new(RATE, 2);
        meter.push(sound);
        meter
    }

    fn db(v: f64) -> f64 {
        10f64.powf(v / 20.0)
    }

    /// The compliance signals of EBU Tech 3341: a 1 kHz tone in both channels
    /// reads as many LUFS as its peak in dBFS, and pauses are left out.
    #[test]
    fn loudness_reads_as_the_standard_says() {
        for level in [-23.0, -33.0] {
            let got = measure(&sine(1000.0, db(level), 20.0, 0.0)).loudness().unwrap();
            assert!((got - level).abs() < 0.1, "{got} LUFS for {level}");
        }
        let parts = [(-36.0, 10.0), (-23.0, 60.0), (-36.0, 10.0)];
        let gated: Vec<f32> = parts.iter().flat_map(|&(l, s)| sine(1000.0, db(l), s, 0.0)).collect();
        let got = measure(&gated).loudness().unwrap();
        assert!((got + 23.0).abs() < 0.1, "{got} LUFS with quiet parts");
        assert_eq!(measure(&vec![0.0; 96_000]).loudness(), None);
        assert_eq!(measure(&sine(1000.0, 0.5, 0.2, 0.0)).loudness(), None);
    }

    #[test]
    fn peaks_between_samples_are_found() {
        // Every sample of it is at 0.707 of its peak.
        let meter = measure(&sine(12_000.0, 0.5, 1.0, PI / 4.0));
        assert!((20.0 * (meter.peak() / 0.5).log10()).abs() < 0.4, "{}", meter.peak());
    }

    #[test]
    fn the_limiter_keeps_peaks_under_the_ceiling_and_the_rest_as_it_was() {
        let ceiling = db(-1.0);
        // Quiet, then a burst well over, then quiet again.
        let mut sound = sine(440.0, 0.3, 1.0, 0.0);
        sound.extend(sine(3001.0, 1.8, 0.2, 0.7));
        sound.extend(sine(440.0, 0.3, 2.0, 0.0));
        let mut limiter = Limiter::new(ceiling, RATE, 2);
        let mut out = Vec::new();
        for chunk in sound.chunks(2 * 777) {
            limiter.push(chunk, &mut out);
        }
        limiter.finish(&mut out);
        assert_eq!(out.len(), sound.len());
        let peak = measure(&out).peak();
        assert!(peak <= ceiling * 1.005, "{peak} over {ceiling}");
        assert!(peak > ceiling * 0.9, "{peak} is far below {ceiling}");
        // In place, and untouched away from the burst.
        let same = |from: f64, to: f64| {
            let (i, j) = ((from * 96_000.0) as usize, (to * 96_000.0) as usize);
            out[i..j].iter().zip(&sound[i..j]).all(|(a, b)| (a - b).abs() < 1e-3)
        };
        assert!(same(0.0, 0.98) && same(2.5, 3.2));
    }
}
