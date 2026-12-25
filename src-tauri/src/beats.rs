//! Timing cards to what is said, in the app: what the transcripts say goes to
//! [`crate::project::beats`].

use tauri::{AppHandle, State};

use crate::project::session::Edit;
use crate::project::{CardChange, ClipId, beats};
use crate::speech::Speech;
use crate::subtitles::gather;
use crate::workspace::Workspace;

/// Has the parts of the card `clip` come on as they are said while it is on
/// screen.
#[tauri::command]
pub async fn card_time(app: AppHandle, workspace: State<'_, Workspace>, speech: State<'_, Speech>, clip: ClipId) -> Result<(), String> {
    // Worked out without the workspace locked, as for subtitles.
    let (version, project) = {
        let inner = workspace.lock();
        (inner.session.version(), inner.session.project().clone())
    };
    let (track, card, run) = project
        .clip(clip)
        .and_then(|(track, c)| Some((track, c.card.as_ref()?, track.card_run(c)?)))
        .ok_or("that card is gone")?;
    let clips = &track.clips[run];
    let (from, to) = (clips[0].start, clips[clips.len() - 1].end());
    let (transcripts, waiting) = gather(&project, &speech.transcripts);
    let said = beats::listen(&project, &transcripts, card, from.as_secs_f64(), to.as_secs_f64());
    if said.beats.iter().all(Option::is_none) {
        return Err(if waiting.is_empty() { "nothing on the card is said while it is on screen" } else { "the speech hasn't been transcribed yet" }.into());
    }
    let edit = Edit::SetCard { clips: clips.iter().map(|c| c.id).collect(), change: CardChange { beats: Some(said.beats), ..Default::default() } };
    let mut inner = workspace.lock();
    if inner.session.version() != version {
        return Err("the project changed meanwhile; try again".into());
    }
    inner.session.edit(&edit).map_err(|e| e.to_string())?;
    inner.publish(&app, true)
}
