//! Changesets: what an agent proposes, held apart from the project until the
//! user applies all, some or none of it.
//!
//! A proposal keeps what it means (an [`Intent`]), not the ops it made, and
//! is worked out again against the project as it stands when applied. So a
//! cut given in media time ("take out 12.3–13.1 s of interview.mp4") stays
//! right when the user edits meanwhile, or applies only some of the
//! proposals. Edits given in timeline time apply as given.

use serde::{Deserialize, Serialize};

use super::edit;
use std::collections::HashMap;

use super::model::{ClipId, EditError, MediaId, Op, Project};
use super::session::{Edit, SessionError, edit_ops, snap};
use super::time::Time;

/// What a proposal does.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Intent {
    /// Takes these stretches of `media`'s own time (seconds) out of the
    /// timeline wherever clips show them, closing the gaps on every track
    /// so they stay in sync.
    CutSource { media: MediaId, ranges: Vec<(f64, f64)> },
    /// A timeline edit, as the UI makes them.
    Edit { edit: Edit },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Proposal {
    pub id: u64,
    /// What it does, in a few words, for the checklist.
    pub label: String,
    pub intent: Intent,
    /// Why it no longer fits the project, if it doesn't.
    pub conflict: Option<String>,
    /// Its ops against the project as it is, after the proposals before it.
    #[serde(skip)]
    pub(super) ops: Vec<Op>,
    /// Ids of what it made when first proposed. Worked out again, it makes
    /// the same ids, so later proposals naming them still find them.
    #[serde(skip)]
    pub(super) made: Vec<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Changeset {
    pub id: u64,
    pub title: String,
    /// Who proposed it, such as the agent's name.
    pub author: String,
    pub proposals: Vec<Proposal>,
    /// The project with the proposals that fit applied: what the author
    /// sees and proposes against.
    #[serde(skip)]
    pub(super) staged: Project,
    /// The project state `staged` and the ops were worked out from.
    #[serde(skip)]
    pub(super) base: u64,
}

impl Changeset {
    pub(super) fn new(id: u64, title: &str, author: &str, project: &Project, state: u64) -> Self {
        Self {
            id,
            title: title.into(),
            author: author.into(),
            proposals: Vec::new(),
            staged: project.clone(),
            base: state,
        }
    }

    /// Works the proposals out again against `project` (in `state`), when
    /// it has changed since they were. Ids made for new clips stay the same
    /// otherwise, so the author can refer to them.
    pub(super) fn rebase(&mut self, project: &Project, state: u64) {
        if self.base == state {
            return;
        }
        let mut staged = project.clone();
        for p in &mut self.proposals {
            p.ops.clear();
            p.conflict = match staged_ops(&staged, &p.intent, &p.made) {
                Ok((ops, next)) => {
                    p.ops = ops;
                    staged = next;
                    None
                }
                // Nothing left to do is not a conflict.
                Err(SessionError::Nothing(_)) => None,
                Err(e) => Some(e.to_string()),
            };
        }
        self.staged = staged;
        self.base = state;
    }

    /// Adds a proposal on top of the others.
    pub(super) fn propose(&mut self, id: u64, label: &str, intent: Intent) -> Result<(), SessionError> {
        let (ops, staged) = staged_ops(&self.staged, &intent, &[])?;
        let made = ops.iter().flat_map(Op::created_ids).collect();
        self.proposals.push(Proposal { id, label: label.into(), intent, conflict: None, ops, made });
        self.staged = staged;
        Ok(())
    }
}

/// The ops for `intent` on `project`, making the ids in `made` where it
/// makes as many things as before, and the project with them applied.
fn staged_ops(project: &Project, intent: &Intent, made: &[u64]) -> Result<(Vec<Op>, Project), SessionError> {
    let ops = intent_ops(project, intent, made)?;
    let mut next = project.clone();
    next.apply_all(ops.clone())?;
    Ok((ops, next))
}

/// The ops for `intent` on `project`, giving what they make the ids in
/// `made` where they make as many things as when first proposed.
pub(super) fn intent_ops(project: &Project, intent: &Intent, made: &[u64]) -> Result<Vec<Op>, SessionError> {
    let ops = match intent {
        Intent::Edit { edit } => {
            // A clip it names that is gone is a conflict to show the user,
            // not nothing to do.
            if let Some(&missing) = named_clips(edit).iter().find(|&&c| project.clip(c).is_none()) {
                return Err(EditError::UnknownClip(missing).into());
            }
            edit_ops(project, edit)?.1
        }
        Intent::CutSource { media, ranges } => cut_source(project, *media, ranges)?,
    };
    Ok(keep_ids(ops, made))
}

fn named_clips(edit: &Edit) -> Vec<ClipId> {
    match edit {
        Edit::Split { clips, .. } | Edit::Delete { clips, .. } | Edit::DetachSound { clips } | Edit::Move { clips, .. } => {
            clips.clone()
        }
        Edit::Trim { clip, .. } => vec![*clip],
    }
}

/// `ops` with the ids they make renamed to `made`, when they make as many.
fn keep_ids(ops: Vec<Op>, made: &[u64]) -> Vec<Op> {
    let now: Vec<u64> = ops.iter().flat_map(Op::created_ids).collect();
    if made.is_empty() || now.len() != made.len() || now == made {
        return ops;
    }
    let map: HashMap<u64, u64> = now.into_iter().zip(made.iter().copied()).collect();
    ops.into_iter().map(|op| op.map_ids(&|id| map.get(&id).copied().unwrap_or(id))).collect()
}

fn cut_source(project: &Project, media: MediaId, ranges: &[(f64, f64)]) -> Result<Vec<Op>, SessionError> {
    if !project.media.contains_key(&media) {
        return Err(EditError::UnknownMedia(media).into());
    }
    let rate = project.settings.rate;
    // Where on the timeline each range is heard, on frames. Ranges come
    // from what is said or not said, so they follow the clips playing the
    // media's sound: once the sound is detached and slipped out of line with
    // the picture, the picture's own times would cut in the wrong places.
    let clips = || project.tracks.iter().flat_map(|t| &t.clips).filter(|c| c.media == media);
    let heard = clips().any(|c| c.sound);
    let mut cuts: Vec<(Time, Time)> = Vec::new();
    for clip in clips().filter(|c| c.sound || !heard) {
        let (source_in, source_out) = (clip.source_in.as_secs_f64(), (clip.source_in + clip.duration).as_secs_f64());
        let offset = clip.start.as_secs_f64() - source_in;
        for &(a, b) in ranges {
            let (a, b) = (a.max(source_in), b.min(source_out));
            if b > a {
                let (start, end) = (snap(a + offset, rate), snap(b + offset, rate));
                if end > start {
                    cuts.push((start, end));
                }
            }
        }
    }
    if cuts.is_empty() {
        return Err(SessionError::Nothing("no clip on the timeline shows those parts of the media"));
    }
    cuts.sort();
    let mut merged: Vec<(Time, Time)> = Vec::new();
    for (s, e) in cuts {
        match merged.last_mut() {
            Some(last) if s <= last.1 => last.1 = last.1.max(e),
            _ => merged.push((s, e)),
        }
    }
    // Latest first, so earlier ranges keep their times.
    let mut scratch = project.clone();
    let mut ops = Vec::new();
    for &(s, e) in merged.iter().rev() {
        let step = edit::ripple_delete(&scratch, s, e)?;
        scratch.apply_all(step.clone())?;
        ops.extend(step);
    }
    Ok(ops)
}
