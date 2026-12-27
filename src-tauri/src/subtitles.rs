//! Subtitles in the app: what the transcripts say goes to
//! [`crate::project::subtitles`], and the UI hears whether the lines still
//! match the cut.

use tauri::{AppHandle, State};

use crate::index::transcript::Transcripts;
use crate::project::session::Edit;
use crate::project::subtitles::{self, Update};
use crate::project::{ClipId, MediaId, Project};
use crate::speech::Speech;
use crate::workspace::Workspace;

/// The transcripts of what is heard in `project`, and the media still without
/// one.
pub fn gather(project: &Project, transcripts: &Transcripts) -> (subtitles::Transcripts, Vec<MediaId>) {
    let mut found = subtitles::Transcripts::new();
    let mut waiting = Vec::new();
    for id in subtitles::media_heard(project) {
        match project.media.get(&id).and_then(|m| transcripts.get(&m.path)) {
            Some(t) => {
                found.insert(id, t);
            }
            None => waiting.push(id),
        }
    }
    (found, waiting)
}

/// How the subtitles and the cut compare.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// Lines whose speech was cut or moved.
    changed: usize,
    /// Lines an update would add.
    added: usize,
    /// Media heard that has no transcript yet.
    waiting: Vec<MediaId>,
}

impl Status {
    fn of(update: &Update, waiting: Vec<MediaId>) -> Self {
        Self { changed: update.remove.len(), added: update.add.len(), waiting }
    }
}

#[tauri::command]
pub async fn subtitles_status(workspace: State<'_, Workspace>, speech: State<'_, Speech>) -> Result<Status, String> {
    let project = workspace.lock().session.project().clone();
    let (transcripts, waiting) = gather(&project, &speech.transcripts);
    Ok(Status::of(&subtitles::update(&project, &transcripts, false), waiting))
}

/// Makes the subtitles, or brings them up to date with the cut; with `fresh`,
/// makes them all again. Says what changed.
#[tauri::command]
pub async fn subtitles_update(app: AppHandle, workspace: State<'_, Workspace>, speech: State<'_, Speech>, fresh: bool) -> Result<Status, String> {
    // Worked out without the workspace locked, for the project as it is now.
    let (version, project) = {
        let inner = workspace.lock();
        (inner.session.version(), inner.session.project().clone())
    };
    let (transcripts, waiting) = gather(&project, &speech.transcripts);
    if transcripts.is_empty() && !waiting.is_empty() {
        return Err("the speech hasn't been transcribed yet".into());
    }
    let update = subtitles::update(&project, &transcripts, fresh);
    let status = Status::of(&update, waiting);
    if update.is_empty() && !fresh {
        return if project.subtitles().is_none() { Err("nothing is said on the timeline".into()) } else { Ok(status) };
    }
    let mut inner = workspace.lock();
    if inner.session.version() != version {
        return Err("the project changed meanwhile; try again".into());
    }
    inner.session.edit(&update.edit(fresh)).map_err(|e| e.to_string())?;
    inner.publish(&app, true)?;
    Ok(status)
}

/// The edit that has the words of `project`'s subtitles coloured as they are
/// said, or no longer.
pub fn colour_words(project: &Project, transcripts: &Transcripts, on: bool) -> Result<Edit, String> {
    let (track, _) = project.subtitles().ok_or("there are no subtitles")?;
    if !on {
        return Ok(Edit::ColourWords { on, words: Vec::new() });
    }
    let (found, _) = gather(project, transcripts);
    let words = subtitles::missing_words(project, &found);
    let timed = |c: &crate::project::Clip| c.spoken.as_ref().is_some_and(|s| !s.words.is_empty());
    if words.is_empty() && !track.clips.is_empty() && !track.clips.iter().any(timed) {
        return Err("there is no transcript to say when these words are said".into());
    }
    Ok(Edit::ColourWords { on, words })
}

#[tauri::command]
pub fn subtitles_colour_words(app: AppHandle, workspace: State<'_, Workspace>, speech: State<'_, Speech>, on: bool) -> Result<(), String> {
    let mut inner = workspace.lock();
    let edit = colour_words(inner.session.project(), &speech.transcripts, on)?;
    inner.session.edit(&edit).map_err(|e| e.to_string())?;
    inner.publish(&app, true)
}

/// Splits a subtitle after its first `words` words, where they end in the
/// sound if the transcript says.
#[tauri::command]
pub fn subtitle_split(app: AppHandle, workspace: State<'_, Workspace>, speech: State<'_, Speech>, clip: ClipId, words: usize) -> Result<(), String> {
    let mut inner = workspace.lock();
    let project = inner.session.project();
    let (transcripts, _) = gather(project, &speech.transcripts);
    let at = project.clip(clip).and_then(|(_, c)| subtitles::split_time(project, &transcripts, c, words));
    inner.session.edit(&Edit::SplitSubtitle { clip, words, at }).map_err(|e| e.to_string())?;
    inner.publish(&app, true)
}
