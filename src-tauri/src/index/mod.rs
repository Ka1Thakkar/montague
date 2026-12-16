//! What Montague knows about each media file, worked out once and then
//! queried cheaply: loudness (for silences) and transcripts.

pub mod loudness;
pub mod models;
pub mod transcript;

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use loudness::Loudness;

/// A name for files made from `original`: its stem plus a hash of its path,
/// size and modification time, so an edited file gets a new name. `None` if
/// the file can't be read.
pub fn cache_key(original: &Path) -> Option<String> {
    let meta = std::fs::metadata(original).ok()?;
    let canonical = original.canonicalize().unwrap_or_else(|_| original.to_path_buf());
    let mut h = std::collections::hash_map::DefaultHasher::new();
    canonical.hash(&mut h);
    meta.len().hash(&mut h);
    meta.modified().ok().hash(&mut h);
    let stem: String = original
        .file_stem()
        .map(|s| s.to_string_lossy().chars().filter(|c| c.is_alphanumeric() || matches!(c, '-' | '_')).take(40).collect())
        .unwrap_or_default();
    Some(format!("{stem}-{:016x}", h.finish()))
}

/// Analyses kept for the files in use, by path.
#[derive(Default)]
pub struct Index {
    loudness: Mutex<HashMap<PathBuf, Option<Arc<Loudness>>>>,
}

impl Index {
    /// `path`'s loudness, measured the first time it is asked for. `None`
    /// when the file has no sound.
    pub fn loudness(&self, path: &Path) -> Result<Option<Arc<Loudness>>, String> {
        if let Some(known) = self.loudness.lock().unwrap_or_else(|e| e.into_inner()).get(path) {
            return Ok(known.clone());
        }
        // Measured unlocked: it takes a while and other files can go ahead.
        let measured = loudness::measure(path, &mut |_| true).map_err(|e| e.to_string())?.map(Arc::new);
        self.loudness.lock().unwrap_or_else(|e| e.into_inner()).insert(path.to_path_buf(), measured.clone());
        Ok(measured)
    }
}
