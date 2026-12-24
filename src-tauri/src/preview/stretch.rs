//! Plays sound faster or slower at the same pitch, for reviewing at 1.5× or
//! 2×. This is WSOLA: the output is short pieces of the input, cross-faded.
//! Each piece is taken from about where the speed says it should be, moved a
//! few milliseconds to where the waveform best carries on from the last one.

/// How much each piece adds to the output. Longer keeps low voices whole;
/// shorter keeps consonants crisp.
const HOP_SECS: f64 = 0.02;

/// How far a piece may move to line up: at least half a period of a low
/// voice (about 60 Hz), either way.
const SEARCH_SECS: f64 = 0.009;

/// Candidates and samples tried in the first, coarse pass of the search.
const COARSE: usize = 4;

pub struct Stretch {
    speed: f64,
    channels: usize,
    /// Frames per piece, and how far it may move.
    hop: usize,
    search: usize,
    /// Interleaved input, from input frame `base`.
    input: Vec<f32>,
    base: usize,
    /// Input frame that carries straight on from the last piece.
    natural: usize,
    /// Pieces put out so far.
    pieces: u64,
}

impl Stretch {
    pub fn new(speed: f64, rate: u32, channels: u16) -> Self {
        let frames = |secs: f64| ((secs * f64::from(rate)) as usize).max(1);
        Self {
            speed,
            channels: usize::from(channels).max(1),
            hop: frames(HOP_SECS),
            search: frames(SEARCH_SECS),
            input: Vec::new(),
            base: 0,
            natural: 0,
            pieces: 0,
        }
    }

    /// Takes in more sound and appends what it makes to `out`.
    pub fn push(&mut self, samples: &[f32], out: &mut Vec<f32>) {
        self.input.extend_from_slice(samples);
        while self.available() >= self.needed() {
            self.piece(out);
        }
    }

    /// The input has ended: appends the rest.
    pub fn finish(&mut self, out: &mut Vec<f32>) {
        let end = self.available();
        while self.target() < end {
            // Silence past the end, for the last pieces to be cut from.
            let needed = self.needed();
            if self.available() < needed {
                self.input.resize((needed - self.base) * self.channels, 0.0);
            }
            self.piece(out);
        }
    }

    /// Input frame reached so far.
    fn available(&self) -> usize {
        self.base + self.input.len() / self.channels
    }

    /// Where the next piece should come from, going by the speed alone.
    fn target(&self) -> usize {
        (self.pieces as f64 * self.hop as f64 * self.speed).round() as usize
    }

    /// Input frame the next piece may read up to.
    fn needed(&self) -> usize {
        self.natural.max(self.target() + self.search) + self.hop
    }

    fn piece(&mut self, out: &mut Vec<f32>) {
        let ch = self.channels;
        let from = self.best_start();
        for i in 0..self.hop {
            let k = i as f32 / self.hop as f32;
            for c in 0..ch {
                let old = self.input[(self.natural - self.base + i) * ch + c];
                let new = self.input[(from - self.base + i) * ch + c];
                out.push(old + (new - old) * k);
            }
        }
        self.natural = from + self.hop;
        self.pieces += 1;
        // Drop what no later piece can reach.
        let keep = self.natural.min(self.target().saturating_sub(self.search)).min(self.available());
        self.input.drain(..(keep - self.base) * ch);
        self.base = keep;
    }

    /// The start, near the target, whose sound is most like what would
    /// follow the last piece.
    fn best_start(&self) -> usize {
        let target = self.target();
        if self.pieces == 0 {
            return target;
        }
        let (low, high) = (target.saturating_sub(self.search).max(self.base), target + self.search);
        let coarse = self.closest((low..=high).step_by(COARSE), COARSE);
        self.closest(coarse.saturating_sub(COARSE - 1).max(low)..=(coarse + COARSE - 1).min(high), 1)
    }

    /// The candidate most like the natural continuation, by normalised
    /// correlation over every `step`th frame.
    fn closest(&self, candidates: impl Iterator<Item = usize>, step: usize) -> usize {
        let ch = self.channels;
        let mono = |frame: usize| self.input[(frame - self.base) * ch..][..ch].iter().sum::<f32>();
        let wanted: Vec<f32> = (0..self.hop).step_by(step).map(|i| mono(self.natural + i)).collect();
        let mut best = (f32::NEG_INFINITY, self.target());
        for start in candidates {
            let (mut dot, mut energy) = (0.0, 1e-9);
            for (i, w) in wanted.iter().enumerate() {
                let x = mono(start + i * step);
                dot += x * w;
                energy += x * x;
            }
            let score = dot / energy.sqrt();
            if score > best.0 {
                best = (score, start);
            }
        }
        best.1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    fn stretched(speed: f64, input: &[f32], channels: u16) -> Vec<f32> {
        let mut s = Stretch::new(speed, RATE, channels);
        let mut out = Vec::new();
        // In odd-sized pieces, as decoders hand sound over.
        for chunk in input.chunks(1021 * usize::from(channels)) {
            s.push(chunk, &mut out);
        }
        s.finish(&mut out);
        out
    }

    fn tone(hz: f64, secs: f64) -> Vec<f32> {
        let n = (secs * f64::from(RATE)) as usize;
        (0..n).map(|i| (i as f64 / f64::from(RATE) * hz * std::f64::consts::TAU).sin() as f32 * 0.5).collect()
    }

    /// Pitch from upward zero crossings.
    fn pitch(samples: &[f32]) -> f64 {
        let ups: Vec<usize> = (1..samples.len()).filter(|&i| samples[i - 1] < 0.0 && samples[i] >= 0.0).collect();
        (ups.len() - 1) as f64 / (ups[ups.len() - 1] - ups[0]) as f64 * f64::from(RATE)
    }

    #[test]
    fn faster_is_shorter_at_the_same_pitch() {
        for speed in [0.5, 1.5, 2.0] {
            for hz in [90.0, 220.0, 1000.0] {
                let out = stretched(speed, &tone(hz, 2.0), 1);
                let secs = out.len() as f64 / f64::from(RATE);
                assert!((secs - 2.0 / speed).abs() <= HOP_SECS, "{speed}×: {secs} s");
                let body = &out[4800..out.len() - 4800];
                assert!((pitch(body) / hz - 1.0).abs() < 0.01, "{hz} Hz at {speed}× came out at {}", pitch(body));
                // Pieces line up, so the level holds between them.
                let level = |s: &[f32]| s.iter().fold(0.0f32, |m, x| m.max(x.abs()));
                assert!(body.chunks(1200).all(|c| level(c) > 0.45), "{hz} Hz at {speed}× dips");
            }
        }
    }

    #[test]
    fn sounds_stay_where_the_speed_puts_them() {
        // A click every half second comes out every quarter second at 2×,
        // or picture and sound would drift apart.
        let mut input = vec![0.0f32; RATE as usize * 20];
        for click in (0..40).map(|i| i * RATE as usize / 2 + 1000) {
            input[click..click + 200].fill(0.9);
        }
        let out = stretched(2.0, &input, 1);
        for click in 0..40 {
            let due = (click * RATE as usize / 2 + 1000) / 2;
            let slack = ((HOP_SECS + SEARCH_SECS) * f64::from(RATE)) as usize;
            let near = &out[due.saturating_sub(slack)..(due + slack).min(out.len())];
            assert!(near.iter().any(|&x| x > 0.2), "click {click} isn't within {slack} frames of {due}");
        }
    }

    #[test]
    fn channels_stay_apart() {
        let left = tone(220.0, 1.0);
        let input: Vec<f32> = left.iter().flat_map(|&l| [l, 0.0]).collect();
        let out = stretched(1.5, &input, 2);
        assert!(out.iter().skip(1).step_by(2).all(|&r| r == 0.0));
        assert!(out.iter().step_by(2).any(|&l| l > 0.4));
    }
}
