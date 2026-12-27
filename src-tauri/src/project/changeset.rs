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

use super::model::{Clip, ClipId, CueEntry, CueKey, CueRef, EditError, Marker, MarkerId, MediaId, Op, Project, ShortId, TrackKind};
use super::session::{Edit, SessionError, edit_ops, respect_locks, snap};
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
    /// Puts these stretches of `media`'s own time (seconds) one after
    /// another at the end of the cut: picture on the lowest video
    /// track, sound alone on the first audio track. A stretch carrying straight on
    /// from the clip before it lengthens that clip instead of adding one.
    /// `marks` are markers to add in the same media, such as the script's
    /// cues in the take.
    Place {
        media: MediaId,
        ranges: Vec<(f64, f64)>,
        #[serde(default)]
        marks: Vec<Mark>,
    },
    /// Classifies script cues.
    SetCues { cues: Vec<CueEntry> },
    /// Fills placeholder `marker` with `media`'s picture from `from`
    /// seconds of its own time, on the video track above the footage.
    Fill { marker: MarkerId, media: MediaId, from: f64 },
}

/// A marker to add, in its media's own seconds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mark {
    pub at: f64,
    pub label: String,
    pub cue: Option<CueRef>,
    /// Seconds, for a placeholder.
    #[serde(default)]
    pub length: Option<f64>,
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
    /// The timeline it is for: a short's, or the full video's.
    pub on: Option<ShortId>,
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
            on: project.on,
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
        // Its short may be gone, and then none of it fits.
        let gone = staged.open(self.on).err();
        if gone.is_some() {
            staged.open(None).expect("the full video's timeline is always there");
        }
        for p in &mut self.proposals {
            p.ops.clear();
            if let Some(gone) = &gone {
                p.conflict = Some(gone.to_string());
                continue;
            }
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
        Intent::Place { media, ranges, marks } => place(project, *media, ranges, marks)?,
        Intent::SetCues { cues } => set_cues(project, cues)?,
        Intent::Fill { marker, media, from } => fill(project, *marker, *media, *from)?,
    };
    Ok(keep_ids(respect_locks(project, ops)?, made))
}

fn named_clips(edit: &Edit) -> Vec<ClipId> {
    match edit {
        Edit::Split { clips, .. } | Edit::Delete { clips, .. } | Edit::DetachSound { clips } | Edit::Move { clips, .. } => {
            clips.clone()
        }
        Edit::Trim { clip, .. } | Edit::SetScene { clip, .. } | Edit::MoveKeys { clip, .. } | Edit::SplitSubtitle { clip, .. } => vec![*clip],
        Edit::SetLevel { clips, .. } | Edit::Place { clips, .. } | Edit::Frame { clips, .. } | Edit::Grade { clips, .. } | Edit::SetTitle { clips, .. } | Edit::SetCard { clips, .. } | Edit::SetLook { clips, .. } | Edit::SetTransition { clips, .. } | Edit::SetSpeed { clips, .. } | Edit::Key { clips, .. } | Edit::Unkey { clips, .. } | Edit::Ease { clips, .. } | Edit::Animate { clips, .. } | Edit::JoinSubtitles { clips } => clips.clone(),
        Edit::WordSubtitles { lines } => lines.iter().map(|(id, _)| *id).collect(),
        Edit::Freeze { clip, .. } => clip.iter().copied().collect(),
        Edit::Subtitles { .. } | Edit::Restore { .. } | Edit::Paste { .. } | Edit::Overlay { .. } | Edit::PlaceMedia { .. } | Edit::RemoveMedia { .. } | Edit::SetFormat { .. } | Edit::AddTitle { .. } | Edit::AddCard { .. } | Edit::AddScene { .. } | Edit::AddTrack { .. } | Edit::RemoveTrack { .. } | Edit::SetTrack { .. } | Edit::AddShort { .. } | Edit::MakeShort { .. } | Edit::RenameShort { .. } | Edit::RemoveShort { .. } => Vec::new(),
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

/// Whether the script `parsed` has the cue `key`.
pub(super) fn has_cue(parsed: &crate::script::Script, key: &CueKey) -> bool {
    (0..parsed.cues.len()).any(|i| parsed.cues[i].text == key.text && crate::script::occurrence(&parsed.cues, i) == key.occurrence)
}

fn set_cues(project: &Project, cues: &[CueEntry]) -> Result<Vec<Op>, SessionError> {
    let mut ops = Vec::new();
    for entry in cues {
        let key = &entry.key;
        let doc = project.script(key.script).ok_or(EditError::UnknownScript(key.script))?;
        let parsed = crate::script::parse(&doc.source);
        if !has_cue(&parsed, key) {
            return Err(EditError::UnknownCue(key.text.clone()).into());
        }
        if project.cue_class(key) != Some(&entry.class) {
            ops.push(Op::SetCue { key: key.clone(), class: Some(entry.class.clone()) });
        }
    }
    if ops.is_empty() {
        return Err(SessionError::Nothing("those cues are already classified that way"));
    }
    Ok(ops)
}

fn fill(project: &Project, marker: MarkerId, media: MediaId, from: f64) -> Result<Vec<Op>, SessionError> {
    let slot = project.markers.iter().find(|k| k.id == marker).ok_or(EditError::UnknownMarker(marker))?;
    let length = slot.length.ok_or(SessionError::Nothing("that marker isn't a placeholder"))?;
    let at = *project.marker_times(slot).first().ok_or(SessionError::Nothing("that placeholder isn't on the timeline"))?;
    let m = project.media.get(&media).ok_or(EditError::UnknownMedia(media))?;
    let video: Vec<_> = project.tracks.iter().filter(|t| t.kind == TrackKind::Video && t.subtitles.is_none()).collect();
    if video.len() < 2 {
        return Err(SessionError::Nothing("there's no video track above the footage to put it on"));
    }
    let rate = project.settings.rate;
    let source_in = snap(from, rate);
    let duration = if m.still { length } else { length.min(m.duration - source_in) };
    if duration <= Time::ZERO {
        return Err(SessionError::Nothing("the file ends before then"));
    }
    let clip = Clip { id: ClipId(project.new_id()), media, start: at, source_in, duration, sound: false, level: Default::default(), placement: Default::default(), grade: Default::default(), title: None, card: None, scene: None, enter: None, exit: None, speed: Default::default(), keys: Default::default(), spoken: None, cue: None };
    Ok(vec![Op::AddClip { track: video[0].id, clip }])
}

fn place(project: &Project, media: MediaId, ranges: &[(f64, f64)], marks: &[Mark]) -> Result<Vec<Op>, SessionError> {
    let m = project.media.get(&media).ok_or(EditError::UnknownMedia(media))?;
    let rate = project.settings.rate;
    let main = |kind| edit::main_track(project, kind);
    let kind = if m.has_video { TrackKind::Video } else { TrackKind::Audio };
    let track = main(kind)
        .ok_or(SessionError::Nothing(if m.has_video { "there's no video track to put it on" } else { "there's no audio track to put it on" }))?
        .id;
    // The cut's end: picture and sound alone carry on from the same place,
    // so the lines stay in script order whichever track they're on.
    let mut at = [TrackKind::Video, TrackKind::Audio].into_iter().filter_map(main).map(|t| t.end()).max().unwrap_or(Time::ZERO);
    let mut scratch = project.clone();
    let mut ops = Vec::new();
    for &(a, b) in ranges {
        let to = snap(b, rate);
        let (from, to) = (snap(a, rate), if m.still { to } else { to.min(m.duration) });
        if to <= from {
            continue;
        }
        let last = scratch.track(track).and_then(|t| t.clips.last()).cloned();
        let op = match last {
            // Carries straight on from the clip before, past its end:
            // lengthen it. (A stretch it already shows is a repeat, and
            // gets a clip of its own.)
            Some(c)
                if c.end() == at
                    && c.media == media
                    && c.speed.is_normal()
                    && from >= c.source_in
                    && from <= c.source_out() + rate.frame()
                    && to > c.source_out() =>
            {
                let out = c.source_out();
                at += to - out;
                Op::SetClip { track, clip: Clip { duration: to - c.source_in, ..c } }
            }
            _ => {
                let clip = Clip { id: ClipId(scratch.new_id()), media, start: at, source_in: from, duration: to - from, sound: true, level: Default::default(), placement: Default::default(), grade: Default::default(), title: None, card: None, scene: None, enter: None, exit: None, speed: Default::default(), keys: Default::default(), spoken: None, cue: None };
                at += to - from;
                Op::AddClip { track, clip }
            }
        };
        scratch.apply(op.clone())?;
        ops.push(op);
    }
    // Placeholders go on a video track above the footage.
    if marks.iter().any(|k| k.length.is_some()) && scratch.tracks.iter().filter(|t| t.kind == TrackKind::Video && t.subtitles.is_none()).count() < 2 {
        let op = edit::add_track(&scratch, TrackKind::Video, "V2", edit::top(&scratch));
        scratch.apply(op.clone())?;
        ops.push(op);
    }
    for mark in marks {
        let at = Time::from_secs_f64(mark.at.max(0.0)).min(m.duration);
        let length = mark.length.map(|l| snap(l, rate)).filter(|&l| l > Time::ZERO);
        // Placing the same take again doesn't mark it twice.
        let near = |t: Time| (t - at).0.abs() < rate.frame().0;
        if scratch.markers.iter().any(|k| k.media == media && k.cue == mark.cue && k.label == mark.label && k.length == length && near(k.at)) {
            continue;
        }
        let op = Op::AddMarker { marker: Marker { id: MarkerId(scratch.new_id()), media, at, label: mark.label.clone(), cue: mark.cue, length } };
        scratch.apply(op.clone())?;
        ops.push(op);
    }
    if ops.is_empty() {
        return Err(SessionError::Nothing("none of those parts of the media are there to place"));
    }
    Ok(ops)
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
        let (source_in, source_out) = (clip.source_in.as_secs_f64(), clip.source_out().as_secs_f64());
        let times = clip.speed.factor().abs();
        for &(a, b) in ranges {
            let (a, b) = (a.max(source_in), b.min(source_out));
            if b > a {
                let into = if clip.speed.reversed() { (source_out - b, source_out - a) } else { (a - source_in, b - source_in) };
                let at = |media: f64| snap(clip.start.as_secs_f64() + media / times, rate);
                let (start, end) = (at(into.0), at(into.1));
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
