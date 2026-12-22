//! Scripts in the open project, as Tauri commands. Script edits change the
//! project (they're saved and undoable) but not the picture, so the player
//! isn't told about them.

use std::path::PathBuf;

use tauri::{AppHandle, State};

use crate::project::ScriptId;
use crate::script::{self, Script};
use crate::workspace::Workspace;

/// The script's sections, spoken words, cues, notes and warnings, with their
/// places in `source` (UTF-16 offsets for the editor).
#[tauri::command]
pub fn script_parse(source: String) -> Script {
    script::parse(&source)
}

/// How fast the script is spoken in its takes, from the transcripts ready
/// so far, or None until enough of it has been recorded.
/// Off the main thread: lining up a long transcript takes a moment.
#[tauri::command]
pub async fn script_pace(
    workspace: State<'_, Workspace>,
    speech: State<'_, crate::speech::Speech>,
    id: ScriptId,
) -> Result<Option<crate::align::Pace>, String> {
    let (source, media) = {
        let inner = workspace.lock();
        let project = inner.session.project();
        let Some(script) = project.script(id) else { return Ok(None) };
        let source = script.source.clone();
        let media: Vec<(u64, PathBuf)> = project.media.values().filter(|m| m.has_audio).map(|m| (m.id.0, m.path.clone())).collect();
        (source, media)
    };
    let heard: Vec<(u64, Vec<crate::index::transcript::Word>)> =
        media.iter().filter_map(|(id, path)| Some((*id, speech.transcripts.get(path)?.words().cloned().collect()))).collect();
    let parsed = script::parse(&source);
    let words: Vec<String> = parsed.words.iter().map(|w| w.text.clone()).collect();
    let lists: Vec<(u64, &[crate::index::transcript::Word])> = heard.iter().map(|(id, w)| (*id, w.as_slice())).collect();
    Ok(crate::align::pace(&crate::align::align(&words, &crate::align::sentences(&parsed.words), &lists)))
}

/// Adds a script to the project and returns its id.
#[tauri::command]
pub fn script_new(app: AppHandle, workspace: State<'_, Workspace>, name: String, source: Option<String>) -> Result<ScriptId, String> {
    let mut inner = workspace.lock();
    let id = inner.session.add_script(&name, source.as_deref().unwrap_or("")).map_err(|e| e.to_string())?;
    inner.publish(&app, false)?;
    Ok(id)
}

/// Replaces a script's text; typing in quick succession is one undo step.
#[tauri::command]
pub fn script_type(app: AppHandle, workspace: State<'_, Workspace>, id: ScriptId, source: String) -> Result<(), String> {
    let mut inner = workspace.lock();
    inner.session.type_script(id, &source).map_err(|e| e.to_string())?;
    inner.publish(&app, false)
}

#[tauri::command]
pub fn script_rename(app: AppHandle, workspace: State<'_, Workspace>, id: ScriptId, name: String) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("a script needs a name".into());
    }
    let mut inner = workspace.lock();
    inner.session.rename_script(id, name).map_err(|e| e.to_string())?;
    inner.publish(&app, false)
}

#[tauri::command]
pub fn script_remove(app: AppHandle, workspace: State<'_, Workspace>, id: ScriptId) -> Result<(), String> {
    let mut inner = workspace.lock();
    inner.session.remove_script(id).map_err(|e| e.to_string())?;
    inner.publish(&app, false)
}

/// Adds a Markdown file as a new script named after it; returns its id. The
/// file itself isn't kept in sync: the project holds its own copy.
#[tauri::command]
pub async fn script_import(app: AppHandle, workspace: State<'_, Workspace>, path: PathBuf) -> Result<ScriptId, String> {
    let source = std::fs::read_to_string(&path).map_err(|e| format!("could not read {}: {e}", path.display()))?;
    let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Script".into());
    let mut inner = workspace.lock();
    let id = inner.session.add_script(&name, &source).map_err(|e| e.to_string())?;
    inner.publish(&app, false)?;
    Ok(id)
}

/// Writes a script's text to a Markdown file, exactly as it is.
#[tauri::command]
pub async fn script_export(workspace: State<'_, Workspace>, id: ScriptId, path: PathBuf) -> Result<(), String> {
    let source = {
        let inner = workspace.lock();
        inner.session.project().script(id).ok_or_else(|| format!("no script {id}"))?.source.clone()
    };
    // Written beside the target and moved into place, so a failed write never
    // leaves half a file where the old one was.
    let partial = path.with_extension("md.partial");
    std::fs::write(&partial, source).map_err(|e| format!("could not write {}: {e}", path.display()))?;
    std::fs::rename(&partial, &path).map_err(|e| {
        let _ = std::fs::remove_file(&partial);
        format!("could not write {}: {e}", path.display())
    })
}
