//! What the timeline draws on clips: waveforms, and small pictures of the
//! footage. Asked for by the UI as clips come into view.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tauri::ipc::Response;
use tauri::{AppHandle, Manager, State};

use crate::index::{peaks, stills};
use crate::preview::decode::{self, Converter, Media, SeekResult};
use crate::project::ShortId;
use crate::workspace::{ProxyState, Workspace};

/// How tall the pictures are, pixels: a track's height on a sharp screen.
pub const HEIGHT: f64 = 116.0;

/// Files kept open, as the pictures of one come many at a time.
const OPEN: usize = 3;

/// How long to decode towards the exact frame. After that the nearest one so
/// far will do: only slow originals, without a proxy yet, get there.
const PATIENCE: Duration = Duration::from_millis(250);

#[derive(Default)]
pub struct Pictures {
    /// The one used last is at the end.
    open: Mutex<Vec<(PathBuf, Media)>>,
}

impl Pictures {
    /// The frame at media time `t` of the file at `path`, as a JPEG `height`
    /// pixels tall.
    pub fn at(&self, path: &Path, t: f64, height: f64) -> Result<Vec<u8>, String> {
        // Taken out while in use, so a slow file doesn't hold up the others.
        let lock = || self.open.lock().unwrap_or_else(|e| e.into_inner());
        let known = {
            let mut open = lock();
            open.iter().position(|(p, _)| p == path).map(|i| open.remove(i).1)
        };
        let mut media = match known {
            Some(media) => media,
            None => {
                decode::init().map_err(|e| e.to_string())?;
                Media::open(path).map_err(|e| e.to_string())?.0
            }
        };
        let frame = if media.is_still() {
            decode::still(path)
        } else {
            let started = Instant::now();
            let (found, _) = media.seek_cancellable(t, &|| started.elapsed() > PATIENCE, &mut |_| {}).map_err(|e| e.to_string())?;
            let (SeekResult::Exact(decoded) | SeekResult::Approximate(decoded)) = found else {
                return Err("nothing to show there".into());
            };
            let frame = Converter::default().convert(&decoded);
            let mut open = lock();
            open.push((path.to_path_buf(), media));
            if open.len() > OPEN {
                open.remove(0);
            }
            frame
        };
        let frame = frame.map_err(|e| e.to_string())?;
        let aspect = if frame.display_aspect > 0.0 { frame.display_aspect } else { 1.0 };
        stills::jpeg(&frame, (height * aspect).round() as u32).map_err(|e| e.to_string())
    }
}

/// Waveforms, measured one file at a time and kept on disk.
struct Waveforms {
    dir: PathBuf,
    measuring: Mutex<()>,
}

pub fn setup(app: &AppHandle) -> Result<(), String> {
    let dir = app.path().app_cache_dir().map_err(|e| e.to_string())?.join("waveforms");
    app.manage(Waveforms { dir, measuring: Mutex::new(()) });
    app.manage(Pictures::default());
    Ok(())
}

async fn in_background(work: impl FnOnce() -> Result<Vec<u8>, String> + Send + 'static) -> Result<Response, String> {
    tauri::async_runtime::spawn_blocking(work).await.map_err(|e| e.to_string())?.map(Response::new)
}

/// A media file's [`peaks`], as bytes; none when it has no sound.
#[tauri::command]
pub async fn clip_waveform(app: AppHandle, media: PathBuf) -> Result<Response, String> {
    in_background(move || {
        let waveforms = app.state::<Waveforms>();
        if let Some(known) = peaks::known(&waveforms.dir, &media) {
            return Ok(known);
        }
        let _one = waveforms.measuring.lock().unwrap_or_else(|e| e.into_inner());
        peaks::cached(&waveforms.dir, &media)
    })
    .await
}

/// The picture at `at` seconds of timeline `on` as it is, or as changeset
/// `changeset` would leave it, as a JPEG at most `width` pixels wide.
#[tauri::command]
pub async fn timeline_picture(workspace: State<'_, Workspace>, on: Option<ShortId>, changeset: Option<u64>, at: f64, width: u32) -> Result<Response, String> {
    let project = {
        let inner = workspace.lock();
        let mut project = match changeset {
            Some(id) => inner.session.staged(id).map_err(|e| e.to_string())?.clone(),
            None => inner.session.project().clone(),
        };
        project.open(on).map_err(|e| e.to_string())?;
        project
    };
    let end = project.duration().as_secs_f64();
    if end <= 0.0 || !at.is_finite() {
        return Err("there is nothing there to show".into());
    }
    in_background(move || {
        let pictures = stills::timeline_pictures(Arc::new(project), &[at.clamp(0.0, end)]).map_err(|e| e.to_string())?;
        Ok(stills::picture_jpegs(&pictures, width.clamp(16, 1280))?.remove(0))
    })
    .await
}

/// The frame at `time` of a media file as a small JPEG, from its proxy when
/// there is one: as tall as those on the timeline, or `height` pixels.
#[tauri::command]
pub async fn clip_picture(app: AppHandle, media: PathBuf, time: f64, height: Option<f64>) -> Result<Response, String> {
    in_background(move || {
        let path = app.state::<ProxyState>().lookup(&media).unwrap_or(media);
        app.state::<Pictures>().at(&path, time, height.unwrap_or(HEIGHT).clamp(16.0, 1080.0))
    })
    .await
}
