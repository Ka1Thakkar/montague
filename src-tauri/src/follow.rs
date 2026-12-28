//! Following a face in the app: the footage is watched in the background, and
//! what is seen goes to [`crate::project::follow`].

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use tauri::{AppHandle, Emitter, Manager, State};

use crate::index::faces;
use crate::project::follow::FacePath;
use crate::project::session::Edit;
use crate::project::{ClipId, Project, TrackKind};
use crate::workspace::{ProxyState, Workspace};

/// The edit that has `clips` follow the face in each, and those with none to
/// follow. `file` picks the file to look at for one of the project's, such as
/// its proxy. `progress` gets how much is done, from 0 to 1, and returns false
/// to stop (giving `None`).
pub fn plan(project: &Project, clips: &[ClipId], file: &dyn Fn(&Path) -> PathBuf, progress: &mut dyn FnMut(f64) -> bool) -> Result<Option<(Edit, Vec<ClipId>)>, String> {
    let mut ids = clips.to_vec();
    ids.sort();
    ids.dedup();
    let footage: Vec<_> = ids.iter().filter_map(|&id| project.clip(id)).filter(|(t, c)| t.kind == TrackKind::Video && !c.is_drawn()).map(|(_, c)| c).collect();
    if footage.is_empty() {
        return Err("no selected clip is footage to frame".into());
    }
    let all: f64 = footage.iter().map(|c| (c.source_out() - c.source_in).as_secs_f64()).sum::<f64>().max(1e-3);
    let (mut faces, mut without, mut done) = (Vec::new(), Vec::new(), 0.0);
    for clip in footage {
        let media = project.media.get(&clip.media).ok_or("that clip's file isn't in the project")?;
        let part = clip.source_in.as_secs_f64()..clip.source_out().as_secs_f64();
        let from = part.start;
        let length = part.end - part.start;
        let Some(watched) = faces::watch(&file(&media.path), part, &mut |at| progress((done + (at - from).clamp(0.0, length)) / all))? else { return Ok(None) };
        done += length;
        let seen = watched.speaker();
        if seen.is_empty() {
            without.push(clip.id);
        } else {
            faces.push(FacePath { clip: clip.id, seen, cuts: watched.cuts });
        }
    }
    if faces.is_empty() {
        return Err(if without.len() == 1 { "no face was found in this clip" } else { "no face was found in these clips" }.into());
    }
    Ok(Some((Edit::Follow { faces }, without)))
}

/// Which search for a face is the one going on; those before it stop.
#[derive(Default)]
pub struct Following(AtomicU64);

/// Has `clips` follow the face in each. Says how many have none, and are left
/// as they were.
#[tauri::command]
pub async fn framing_follow(app: AppHandle, clips: Vec<ClipId>) -> Result<usize, String> {
    let turn = app.state::<Following>().0.fetch_add(1, Ordering::AcqRel) + 1;
    let project = app.state::<Workspace>().lock().session.project().clone();
    let background = app.clone();
    let found = tauri::async_runtime::spawn_blocking(move || {
        let app = background;
        let (following, proxies) = (app.state::<Following>(), app.state::<ProxyState>());
        let mut told = 0.0;
        plan(&project, &clips, &|path| proxies.lookup(path).unwrap_or_else(|| path.into()), &mut |done| {
            if done >= told + 0.01 {
                told = done;
                let _ = app.emit("follow://progress", done);
            }
            following.0.load(Ordering::Acquire) == turn
        })
    });
    let Some((edit, without)) = found.await.map_err(|e| e.to_string())?? else { return Ok(0) };
    if app.state::<Following>().0.load(Ordering::Acquire) != turn {
        return Ok(0);
    }
    // Changed meanwhile, a clip still follows what of it was looked at.
    let workspace = app.state::<Workspace>();
    let mut inner = workspace.lock();
    inner.session.edit(&edit).map_err(|e| e.to_string())?;
    inner.publish(&app, true)?;
    Ok(without.len())
}

/// Stops looking, and leaves the clips as they are.
#[tauri::command]
pub fn framing_follow_stop(following: State<'_, Following>) {
    following.0.fetch_add(1, Ordering::AcqRel);
}
