//! How loud a file's sound is, finely enough to draw its waveform.

use std::path::{Path, PathBuf};

use super::loudness::RATE;
use crate::preview::audio::AudioDecoder;
use crate::preview::decode::{self, Error};

/// Peaks for each second of sound.
pub const PER_SEC: usize = 200;

/// The loudest sample in each 1/[`PER_SEC`] s of `path`'s sound, from the
/// file's time 0. Each is the square root of its level, 255 at full scale, so
/// quiet speech keeps some detail. Empty when there is no sound.
pub fn measure(path: &Path) -> Result<Vec<u8>, Error> {
    decode::init()?;
    let Some((mut decoder, _)) = AudioDecoder::open_aligned(path, RATE, 1)? else {
        return Ok(Vec::new());
    };
    let window = RATE as usize / PER_SEC;
    let peak = |samples: &[f32]| (samples.iter().fold(0.0f32, |p, s| p.max(s.abs())).min(1.0).sqrt() * 255.0).round() as u8;
    let mut peaks = Vec::new();
    let mut pending: Vec<f32> = Vec::new();
    while decoder.read(&mut pending)? {
        let whole = pending.len() / window * window;
        peaks.extend(pending.drain(..whole).as_slice().chunks_exact(window).map(peak));
    }
    peaks.extend(pending.chunks(window).map(peak));
    Ok(peaks)
}

fn file(dir: &Path, path: &Path) -> Option<PathBuf> {
    Some(dir.join(format!("{}.peaks", super::cache_key(path)?)))
}

/// What [`cached`] kept in `dir` for the file at `path`, if it has been.
pub fn known(dir: &Path, path: &Path) -> Option<Vec<u8>> {
    std::fs::read(file(dir, path)?).ok()
}

/// [`measure`], kept in `dir` for next time.
pub fn cached(dir: &Path, path: &Path) -> Result<Vec<u8>, String> {
    let file = file(dir, path).ok_or_else(|| format!("can't read {}", path.display()))?;
    if let Some(known) = known(dir, path) {
        return Ok(known);
    }
    let peaks = measure(path).map_err(|e| e.to_string())?;
    // Not being able to keep them only costs measuring them again.
    let partial = file.with_extension("part");
    let _ = std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&partial, &peaks)).and_then(|()| std::fs::rename(&partial, &file));
    Ok(peaks)
}
