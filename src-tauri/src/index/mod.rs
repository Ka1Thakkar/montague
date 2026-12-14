//! What Montague knows about each media file, worked out once and then
//! queried cheaply: loudness (for silences) now, transcripts next.

pub mod loudness;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use loudness::Loudness;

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
