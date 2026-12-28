//! What Montague knows about each media file, worked out once and then
//! queried cheaply: loudness (for silences), shots, transcripts, and what
//! agents saw. Faces are looked for each time.

pub mod descriptions;
pub mod faces;
pub mod loudness;
pub mod models;
pub mod peaks;
pub mod shots;
pub mod stills;
pub mod subject;
pub mod transcript;

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::{Arc, Mutex};

use loudness::Loudness;
use shots::Shots;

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

/// Analyses kept for the files in use, by [`cache_key`], so a file changed
/// in place is measured again.
#[derive(Default)]
pub struct Index {
    loudness: Mutex<HashMap<String, Option<Arc<Loudness>>>>,
    shots: Mutex<HashMap<String, Option<Arc<Shots>>>>,
    /// What agents saw in each file.
    pub descriptions: descriptions::Descriptions,
}

impl Index {
    /// An index that keeps agents' descriptions in `dir`.
    pub fn with_descriptions_in(dir: std::path::PathBuf) -> Index {
        Index { descriptions: descriptions::Descriptions::in_dir(dir), ..Index::default() }
    }

    /// `path`'s loudness, measured the first time it is asked for. `None`
    /// when the file has no sound.
    pub fn loudness(&self, path: &Path) -> Result<Option<Arc<Loudness>>, String> {
        let key = cache_key(path).ok_or_else(|| format!("can't read {}", path.display()))?;
        if let Some(known) = self.loudness.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
            return Ok(known.clone());
        }
        // Measured unlocked: it takes a while and other files can go ahead.
        let measured = loudness::measure(path, &mut |_| true).map_err(|e| e.to_string())?.map(Arc::new);
        self.loudness.lock().unwrap_or_else(|e| e.into_inner()).insert(key, measured.clone());
        Ok(measured)
    }

    /// `path`'s shots, found the first time they are asked for. `None` when
    /// the file has no picture.
    pub fn shots(&self, path: &Path) -> Result<Option<Arc<Shots>>, String> {
        let key = cache_key(path).ok_or_else(|| format!("can't read {}", path.display()))?;
        if let Some(known) = self.shots.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
            return Ok(known.clone());
        }
        let found = shots::detect(path, &mut |_| true).map_err(|e| e.to_string())?.map(Arc::new);
        self.shots.lock().unwrap_or_else(|e| e.into_inner()).insert(key, found.clone());
        Ok(found)
    }
}
