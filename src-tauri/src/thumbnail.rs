//! A thumbnail as a picture file, and small ones of it for the UI. What is on
//! it is in [`crate::project::thumbnail`].

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tauri::ipc::Response;
use tauri::State;

use crate::index::stills::{self, ImageKind};
use crate::project::thumbnail::{MOMENT, SIZE};
use crate::project::{Project, ShortId};
use crate::workspace::Workspace;

/// The biggest file YouTube has long taken everywhere, bytes.
pub const LARGEST: usize = 2_000_000;

/// JPEG qualities to try, best first, until the file is small enough.
const QUALITIES: [usize; 6] = [2, 3, 5, 8, 12, 20];

/// What was written, for the UI.
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Written {
    pub path: PathBuf,
    pub bytes: usize,
    /// It is bigger than [`LARGEST`].
    pub large: bool,
}

/// The open thumbnail of `project`, `width` pixels wide.
pub fn draw(project: &Project, width: u32) -> Result<ffmpeg_next::frame::Video, String> {
    if !project.on_thumbnail() {
        return Err("that isn't a thumbnail".into());
    }
    let height = (f64::from(width) * f64::from(SIZE.1) / f64::from(SIZE.0)).round() as u32;
    // Drawn at the size it is wanted, so words stay sharp.
    let mut project = project.clone();
    (project.settings.width, project.settings.height) = (width & !1, height & !1);
    let (width, height) = (project.settings.width, project.settings.height);
    let picture = if project.duration().0 > 0 {
        crate::preview::lut::check(&project)?;
        crate::preview::cutout::check(&project)?;
        stills::timeline_pictures(Arc::new(project), &[MOMENT]).map_err(|e| e.to_string())?.remove(0)
    } else {
        Arc::new(crate::preview::Picture { layers: Vec::new(), aspect: f64::from(width) / f64::from(height) })
    };
    stills::draw(picture, width, height)
}

/// Writes the open thumbnail of `project` to `path`, as a PNG if it is named
/// one and otherwise as a JPEG that is as good as [`LARGEST`] allows.
pub fn write(project: &Project, path: &Path) -> Result<Written, String> {
    if project.duration().0 <= 0 {
        return Err("the thumbnail is empty".into());
    }
    let same = |a: &Path, b: &Path| a == b || a.canonicalize().is_ok_and(|a| b.canonicalize().is_ok_and(|b| a == b));
    if project.media.values().any(|m| same(&m.path, path)) {
        return Err(format!("{} is used in the project, so the thumbnail can't replace it", path.display()));
    }
    let drawn = draw(project, SIZE.0)?;
    let bytes = if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")) {
        stills::image(&drawn, ImageKind::Png).map_err(|e| e.to_string())?
    } else {
        let mut bytes = Vec::new();
        for quality in QUALITIES {
            bytes = stills::image(&drawn, ImageKind::Jpeg { quality }).map_err(|e| e.to_string())?;
            if bytes.len() <= LARGEST {
                break;
            }
        }
        bytes
    };
    // Whole or not at all.
    let name = path.file_name().ok_or("the file needs a name")?.to_string_lossy();
    let partial = path.with_file_name(format!(".{name}.part"));
    std::fs::write(&partial, &bytes).and_then(|()| std::fs::rename(&partial, path)).map_err(|e| {
        let _ = std::fs::remove_file(&partial);
        format!("could not write {}: {e}", path.display())
    })?;
    Ok(Written { path: path.to_path_buf(), bytes: bytes.len(), large: bytes.len() > LARGEST })
}

/// The thumbnail `short` as it is, or as changeset `changeset` would leave
/// it, as a JPEG `width` pixels wide.
#[tauri::command]
pub async fn thumbnail_picture(workspace: State<'_, Workspace>, short: ShortId, changeset: Option<u64>, width: u32) -> Result<Response, String> {
    let project = {
        let inner = workspace.lock();
        let mut project = match changeset {
            Some(id) => inner.session.staged(id).map_err(|e| e.to_string())?.clone(),
            None => inner.session.project().clone(),
        };
        project.open(Some(short)).map_err(|e| e.to_string())?;
        project
    };
    let made = tauri::async_runtime::spawn_blocking(move || {
        let drawn = draw(&project, width.clamp(16, SIZE.0))?;
        stills::image(&drawn, ImageKind::Jpeg { quality: 3 }).map_err(|e| e.to_string())
    });
    made.await.map_err(|e| e.to_string())?.map(Response::new)
}

/// Writes the open thumbnail to `path`.
#[tauri::command]
pub async fn thumbnail_export(workspace: State<'_, Workspace>, path: PathBuf) -> Result<Written, String> {
    let project = workspace.lock().session.project().clone();
    tauri::async_runtime::spawn_blocking(move || write(&project, &path)).await.map_err(|e| e.to_string())?
}
