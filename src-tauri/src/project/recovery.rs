//! Copies of unsaved work, kept so a crash loses at most a few seconds.
//!
//! Each run of Montague has a slot of its own in the recovery folder: a
//! project folder (`{id}.montague`) and a note of where the project came from
//! (`{id}.json`). The slot is written while there are unsaved changes and
//! removed when there aren't. A slot still there at the next launch belongs
//! to a run that ended without cleaning up, and is offered for restoring.
//! The user's own project file is never written here.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::Project;
use super::store::{self, StoreError};

/// What a slot holds, for offering it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Slot {
    pub id: String,
    /// Where the project was last saved; `None` if it never was.
    pub origin: Option<PathBuf>,
    /// When the copy was written, milliseconds since the Unix epoch.
    pub written: u64,
}

pub struct Recovery {
    dir: PathBuf,
    own: String,
}

impl Recovery {
    /// The slot for this run, in `dir`.
    pub fn new(dir: PathBuf) -> Recovery {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        Recovery { dir, own: format!("{}-{nanos:x}", std::process::id()) }
    }

    pub fn own_id(&self) -> &str {
        &self.own
    }

    fn project_dir(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.montague"))
    }

    fn note(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }

    /// Keeps a copy of `project`, which belongs at `origin`.
    pub fn write(&self, project: &Project, origin: Option<&Path>) -> Result<(), StoreError> {
        // The project first: a note without its project is ignored, so a
        // crash between the two leaves the previous copy or nothing.
        store::save(project, &self.project_dir(&self.own))?;
        let written = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
        let slot = Slot { id: self.own.clone(), origin: origin.map(Path::to_path_buf), written };
        let json = serde_json::to_vec_pretty(&slot).map_err(StoreError::Format)?;
        let tmp = self.dir.join(format!(".{}.json.tmp", self.own));
        fs::write(&tmp, json)?;
        fs::rename(&tmp, self.note(&self.own))?;
        Ok(())
    }

    /// Removes this run's copy: there is nothing unsaved.
    pub fn clear(&self) {
        remove(&self.dir, &self.own);
    }

    /// Copies left by other runs, newest first.
    pub fn others(&self) -> Vec<Slot> {
        let Ok(entries) = fs::read_dir(&self.dir) else { return Vec::new() };
        let mut slots: Vec<Slot> = entries
            .filter_map(|e| {
                let path = e.ok()?.path();
                let id = path.file_name()?.to_str()?.strip_suffix(".json")?.to_string();
                if id == self.own || !valid_id(&id) || !self.project_dir(&id).join(store::PROJECT_FILE).is_file() {
                    return None;
                }
                let slot: Slot = serde_json::from_slice(&fs::read(&path).ok()?).ok()?;
                (slot.id == id).then_some(slot)
            })
            .collect();
        slots.sort_by_key(|s| std::cmp::Reverse(s.written));
        slots
    }

    /// The project kept in another run's slot `id`, and where it belongs.
    pub fn load(&self, id: &str) -> Result<(Project, Option<PathBuf>), StoreError> {
        let slot = self.others().into_iter().find(|s| s.id == id).ok_or_else(|| {
            StoreError::Io(io::Error::new(io::ErrorKind::NotFound, "that recovered copy is gone"))
        })?;
        Ok((store::load(&self.project_dir(id))?, slot.origin))
    }

    /// Throws away another run's slot `id`.
    pub fn discard(&self, id: &str) {
        if id != self.own && valid_id(id) {
            remove(&self.dir, id);
        }
    }
}

/// Ids are made here, from digits, letters and dashes; anything else
/// (a path, say) is refused.
fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn remove(dir: &Path, id: &str) {
    // The note first, so a half-removed slot is never offered.
    let _ = fs::remove_file(dir.join(format!("{id}.json")));
    let _ = fs::remove_dir_all(dir.join(format!("{id}.montague")));
}
