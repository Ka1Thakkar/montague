//! Saving and loading a project folder (`Name.montague/project.json`).
//! Writes go to a temporary file that is renamed into place, so a crash or a
//! full disk never leaves a half-written project.

use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use super::model::{FORMAT_VERSION, Project};

pub const PROJECT_FILE: &str = "project.json";

#[derive(Debug)]
pub enum StoreError {
    Io(io::Error),
    Format(serde_json::Error),
    /// Written by a newer Montague.
    UnsupportedVersion(u32),
    Invalid(super::model::EditError),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StoreError::Io(e) => write!(f, "{e}"),
            StoreError::Format(e) => write!(f, "project file is malformed: {e}"),
            StoreError::UnsupportedVersion(v) => {
                write!(f, "project format {v} is newer than this Montague supports ({FORMAT_VERSION})")
            }
            StoreError::Invalid(e) => write!(f, "project is inconsistent: {e}"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<io::Error> for StoreError {
    fn from(e: io::Error) -> Self {
        StoreError::Io(e)
    }
}

/// Saves in this process happen one at a time, so the last one started is
/// the one left on disk.
static SAVING: Mutex<()> = Mutex::new(());

pub fn save(project: &Project, dir: &Path) -> Result<(), StoreError> {
    // Files have the full video's timeline in its own place.
    let mut project = std::borrow::Cow::Borrowed(project);
    if project.on.is_some() {
        project.to_mut().open(None).map_err(StoreError::Invalid)?;
    }
    let json = serde_json::to_vec_pretty(&project).map_err(StoreError::Format)?;
    let _guard = SAVING.lock().unwrap_or_else(|e| e.into_inner());
    let created = !dir.exists();
    fs::create_dir_all(dir)?;

    // A temporary file of our own (never shared with another save), written
    // and flushed in full before it replaces the project file.
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let tmp = dir.join(format!(
        ".{PROJECT_FILE}.{}.{}.tmp",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let written = (|| {
        let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        file.write_all(&json)?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        fs::rename(&tmp, dir.join(PROJECT_FILE))
    })();
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    // Make the rename durable, and the folder itself if this save made it.
    sync_dir(dir)?;
    if created && let Some(parent) = dir.parent() {
        // A relative path like `Name.montague` has an empty parent.
        sync_dir(if parent.as_os_str().is_empty() { Path::new(".") } else { parent })?;
    }
    Ok(())
}

#[cfg(unix)]
fn sync_dir(dir: &Path) -> io::Result<()> {
    fs::File::open(dir)?.sync_all()
}

/// Windows can't open a directory to flush it; NTFS journals the rename.
#[cfg(not(unix))]
fn sync_dir(_: &Path) -> io::Result<()> {
    Ok(())
}

pub fn load(dir: &Path) -> Result<Project, StoreError> {
    let bytes = fs::read(dir.join(PROJECT_FILE))?;
    // Check the version before the full parse, so a newer file reports that
    // rather than a confusing field error.
    #[derive(serde::Deserialize)]
    struct Version {
        version: u32,
    }
    let Version { version } = serde_json::from_slice(&bytes).map_err(StoreError::Format)?;
    if version > FORMAT_VERSION {
        return Err(StoreError::UnsupportedVersion(version));
    }
    let mut project: Project = serde_json::from_slice(&bytes).map_err(StoreError::Format)?;
    // Saved again, it may hold what older versions can't read.
    project.version = FORMAT_VERSION;
    project.validate().map_err(StoreError::Invalid)?;
    project.open(None).map_err(StoreError::Invalid)?;
    Ok(project)
}
