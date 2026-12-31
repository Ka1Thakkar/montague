//! Crash recovery for the open project. A background thread copies it to this
//! run's recovery slot every couple of seconds while it has unsaved changes,
//! and removes the copy once it has none. The UI asks at launch about copies
//! that earlier runs left behind.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use tauri::{AppHandle, Manager, State};

use crate::project::recovery::{Recovery, Slot};
use crate::project::session::{Session, Version};
use crate::workspace::Workspace;

/// How often unsaved changes are copied.
const EVERY: Duration = Duration::from_secs(2);

pub struct Recoveries {
    recovery: Arc<Recovery>,
    /// Held while writing or clearing this run's slot; true once Montague is
    /// quitting, after which nothing more is written.
    quitting: Arc<Mutex<bool>>,
}

pub fn setup(app: &AppHandle) -> Result<(), String> {
    let dir = app.path().app_data_dir().map_err(|e| e.to_string())?.join("recovery");
    let recovery = Arc::new(Recovery::new(dir));
    let quitting = Arc::new(Mutex::new(false));
    app.manage(Recoveries { recovery: recovery.clone(), quitting: quitting.clone() });
    let app = app.clone();
    std::thread::Builder::new()
        .name("montague-recovery".into())
        .spawn(move || {
            // The version last copied, if a copy is on disk.
            let mut copied: Option<Version> = None;
            loop {
                std::thread::sleep(EVERY);
                let wanted = {
                    let workspace = app.state::<Workspace>();
                    let inner = workspace.lock();
                    let session = &inner.session;
                    if !session.dirty() {
                        None
                    } else if copied == Some(session.version()) {
                        continue;
                    } else {
                        Some((session.version(), session.project().clone(), session.path().map(|p| p.to_path_buf())))
                    }
                };
                let quitting = quitting.lock().unwrap_or_else(|e| e.into_inner());
                if *quitting {
                    return;
                }
                match wanted {
                    None => {
                        if copied.take().is_some() {
                            recovery.clear();
                        }
                    }
                    Some((version, project, origin)) => match recovery.write(&project, origin.as_deref()) {
                        Ok(()) => copied = Some(version),
                        Err(e) => eprintln!("[recovery] couldn't keep a copy of unsaved changes: {e}"),
                    },
                }
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// A normal quit: whatever was unsaved, the user chose to leave it.
pub fn clear(recoveries: &Recoveries) {
    let mut quitting = recoveries.quitting.lock().unwrap_or_else(|e| e.into_inner());
    *quitting = true;
    recoveries.recovery.clear();
}

/// Copies earlier runs left behind, newest first.
#[tauri::command]
pub fn recovery_list(recoveries: State<'_, Recoveries>) -> Vec<Slot> {
    recoveries.recovery.others()
}

/// Opens copy `id` in place of the open project, as unsaved changes to the
/// project it came from, and forgets the copy (this run keeps its own).
#[tauri::command]
pub async fn recovery_restore(app: AppHandle, recoveries: State<'_, Recoveries>, workspace: State<'_, Workspace>, id: String) -> Result<(), String> {
    let asked = workspace.lock().session.version();
    let recovery = &recoveries.recovery;
    let (project, origin) = recovery.load(&id).map_err(|e| format!("couldn't restore the copy: {e}"))?;
    let mut inner = workspace.lock();
    if inner.session.version() != asked {
        return Err("the project changed while restoring; restore it again to replace it".into());
    }
    // This run's slot takes the copy over before the old one goes, so a
    // crash now still leaves it somewhere. A small write, so the workspace
    // stays locked for it: the slot then always holds the open project.
    {
        let quitting = recoveries.quitting.lock().unwrap_or_else(|e| e.into_inner());
        if *quitting {
            return Err("Montague is quitting".into());
        }
        recovery.write(&project, origin.as_deref()).map_err(|e| format!("couldn't restore the copy: {e}"))?;
    }
    crate::fonts::Fonts::open(&app, origin.as_deref());
    inner.session = Session::recovered(project, origin);
    inner.publish(&app, true)?;
    drop(inner);
    recovery.discard(&id);
    Ok(())
}

#[tauri::command]
pub fn recovery_discard(recoveries: State<'_, Recoveries>, id: String) {
    recoveries.recovery.discard(&id);
}
