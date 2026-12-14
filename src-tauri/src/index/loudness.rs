//! Loudness over short windows, measured once per media file, and the
//! silences in it at whatever threshold is asked for.

use std::path::Path;

use crate::preview::audio::AudioDecoder;
use crate::preview::decode::{self, Error};

/// Analysis sample rate. Mono at 16 kHz is plenty for loudness and is what
/// speech recognition wants too.
pub const RATE: u32 = 16_000;

/// Window length, seconds.
pub const WINDOW_SECS: f64 = 0.01;

/// Quieter than this counts as digital silence, dBFS.
const FLOOR_DB: f32 = -120.0;

/// RMS level of each [`WINDOW_SECS`] window of a file's sound, in dBFS, from
/// the file's time 0 (its first video frame, as the preview counts it).
#[derive(Clone, Debug)]
pub struct Loudness {
    pub db: Vec<f32>,
}

/// A quiet stretch, seconds of media time.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
pub struct Silence {
    pub start: f64,
    pub end: f64,
    /// Loudest window inside, dBFS.
    pub peak_db: f32,
}

/// Measures `path`'s sound. `None` when it has none. `progress` gets the
/// media time reached and returns false to stop early (which gives `None`).
pub fn measure(path: &Path, progress: &mut dyn FnMut(f64) -> bool) -> Result<Option<Loudness>, Error> {
    decode::init()?;
    let Some((mut decoder, _)) = AudioDecoder::open_aligned(path, RATE, 1)? else {
        return Ok(None);
    };
    let window = (WINDOW_SECS * f64::from(RATE)) as usize;
    let mut db = Vec::new();
    let mut pending: Vec<f32> = Vec::new();
    let mut chunk = Vec::new();
    let flush = |samples: &[f32], db: &mut Vec<f32>| {
        let mean = samples.iter().map(|s| f64::from(*s) * f64::from(*s)).sum::<f64>() / samples.len().max(1) as f64;
        db.push(((10.0 * mean.log10()) as f32).max(FLOOR_DB));
    };
    loop {
        chunk.clear();
        let more = decoder.read(&mut chunk)?;
        pending.extend_from_slice(&chunk);
        let whole = pending.len() / window * window;
        for w in pending[..whole].chunks_exact(window) {
            flush(w, &mut db);
        }
        pending.drain(..whole);
        if !more {
            break;
        }
        if !progress(db.len() as f64 * WINDOW_SECS) {
            return Ok(None);
        }
    }
    if !pending.is_empty() {
        flush(&pending, &mut db);
    }
    Ok(Some(Loudness { db }))
}

impl Loudness {
    /// Length measured, seconds.
    pub fn duration(&self) -> f64 {
        self.db.len() as f64 * WINDOW_SECS
    }

    /// Stretches quieter than `threshold_db` for at least `min_secs`, each
    /// shrunk by `pad_secs` at both ends so a little room tone stays next to
    /// the sound around it (not at the start or end of the file).
    pub fn silences(&self, threshold_db: f32, min_secs: f64, pad_secs: f64) -> Vec<Silence> {
        let duration = self.duration();
        let mut out = Vec::new();
        let mut i = 0;
        while i < self.db.len() {
            if self.db[i] >= threshold_db {
                i += 1;
                continue;
            }
            let run = i;
            let mut peak = FLOOR_DB;
            while i < self.db.len() && self.db[i] < threshold_db {
                peak = peak.max(self.db[i]);
                i += 1;
            }
            let (start, end) = (run as f64 * WINDOW_SECS, (i as f64 * WINDOW_SECS).min(duration));
            if end - start < min_secs {
                continue;
            }
            let start = if run == 0 { start } else { start + pad_secs };
            let end = if i == self.db.len() { end } else { end - pad_secs };
            if end > start {
                out.push(Silence { start, end, peak_db: peak });
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loudness(levels: &[(f32, usize)]) -> Loudness {
        Loudness { db: levels.iter().flat_map(|&(db, n)| std::iter::repeat_n(db, n)).collect() }
    }

    #[test]
    fn silences_need_the_minimum_length_and_keep_padding_inside_the_file() {
        // 0.5 s quiet, 1 s loud, 0.2 s quiet, 1 s loud, 0.8 s quiet (to the end).
        let l = loudness(&[(-60.0, 50), (-10.0, 100), (-50.0, 20), (-10.0, 100), (-70.0, 80)]);
        let s = l.silences(-40.0, 0.3, 0.05);
        assert_eq!(s.len(), 2, "{s:?}");
        // At the start of the file: no padding before it.
        assert!((s[0].start - 0.0).abs() < 1e-9 && (s[0].end - 0.45).abs() < 1e-9);
        assert_eq!(s[0].peak_db, -60.0);
        // At the end of the file: no padding after it.
        assert!((s[1].start - 2.75).abs() < 1e-9 && (s[1].end - 3.5).abs() < 1e-9);
        // A lower threshold finds less.
        assert_eq!(l.silences(-65.0, 0.3, 0.05).len(), 1);
    }
}
