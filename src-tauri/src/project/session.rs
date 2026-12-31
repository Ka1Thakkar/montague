//! The open project as the user edits it: the project, its undo history,
//! where it is saved and whether it has changed since. The UI's edits arrive
//! here as [`Edit`]s and become one undoable [`Transaction`] each.
//! Independent of Tauri and FFmpeg (imports arrive already probed), so it is
//! tested headless.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::changeset::{self, Changeset, Intent, Proposal, intent_ops};
use super::edit;
use super::follow::{self, FacePath};
use super::framing::{self, Framing};
use super::grade::{Grade, GradeChange};
use super::keys::{Ease, Key, Prop};
use super::model::{Clip, ClipId, Crop, CueKey, CutOut, EditError, History, Level, Marker, MarkerId, Media, MediaId, Placement, Op, Project, ScriptDoc, ScriptId, Settings, Short, ShortId, Track, TrackId, TrackKind, Transaction};
use super::store::{self, StoreError};
use super::speed::Speed;
use super::thumbnail;
use super::subtitles::{self, NewLine, SaidWord, Spoken, Stretch, Subtitles};
use super::card::{Card, CardChange, Template};
use super::look::CardLookChange;
use super::scene::{Scene, SceneChange};
use super::time::{Rate, Time};
use super::title::{Color, Title, TitleChange, TitleStyle};
use super::cursor::CursorChange;
use super::zoom::{self, Ground, Mount, MountChange, Zoom};
use super::transition::{Direction, Transition, TransitionKind};

pub const PROJECT_EXTENSION: &str = "montague";

const TYPING_LABEL: &str = "Typing";
const TITLE_LABEL: &str = "Change Title";
const CARD_LABEL: &str = "Change Card";
const SCENE_LABEL: &str = "Change Scene";

/// How long a new title or card shows for, seconds.
pub const TITLE_SECS: f64 = 4.0;

/// How long a new transition takes, seconds.
const TRANSITION_SECS: f64 = 0.5;

/// How long a new freeze frame holds, seconds.
const FREEZE_SECS: f64 = 2.0;

/// What import needs to know about a file, read by the caller.
#[derive(Clone, Debug)]
pub struct Probe {
    pub path: PathBuf,
    pub duration: Time,
    pub has_video: bool,
    pub has_audio: bool,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    /// A picture that doesn't move.
    pub still: bool,
    /// Width over height as displayed; 0 without a picture.
    pub aspect: f64,
}

/// An edit from the UI. Times are timeline seconds and snap to frames.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Edit {
    /// Splits `clips` at `at`, or when none are given, every clip on every
    /// track under `at`, so the tracks stay cut together.
    Split { at: f64, clips: Vec<ClipId> },
    /// Removes the clips. With `ripple`, their time is taken out of every
    /// track and what follows moves up, so the tracks stay in sync.
    Delete { clips: Vec<ClipId>, ripple: bool },
    /// Moves each video clip's own sound to a clip on an audio track with
    /// room for it, adding a track when none has.
    DetachSound { clips: Vec<ClipId> },
    /// Moves one edge of a clip to timeline time `to`.
    Trim { clip: ClipId, edge: edit::Edge, to: f64 },
    /// Has clips show what comes `by` seconds later in their media, or with a
    /// negative one earlier, without moving them.
    Slip { clips: Vec<ClipId>, by: f64 },
    /// Moves the cut between `clip` and the one that follows right on to
    /// timeline time `to`, and nothing else.
    Roll { clip: ClipId, to: f64 },
    /// Moves clips by whole frames, or with `slip`, what they show. Those
    /// that follow each other quickly are one undo step.
    Nudge {
        clips: Vec<ClipId>,
        frames: i32,
        #[serde(default)]
        slip: bool,
    },
    /// Marks the moment of the footage that is on at timeline second `at`, or
    /// with `media`, that second of the file. With no label it gets a number.
    AddMarker {
        at: f64,
        #[serde(default)]
        media: Option<MediaId>,
        #[serde(default)]
        label: Option<String>,
    },
    /// Renames a marker, or moves it to timeline second `to`.
    SetMarker {
        marker: MarkerId,
        #[serde(default)]
        label: Option<String>,
        #[serde(default)]
        to: Option<f64>,
    },
    RemoveMarker { marker: MarkerId },
    /// Moves clips by `by` seconds (negative is earlier), and onto `track`
    /// when given; changing track needs all the clips on one track.
    Move { clips: Vec<ClipId>, by: f64, track: Option<TrackId> },
    /// Brings back `from`–`to` seconds of `media`'s own time where a cut
    /// took it out, making room on every track. `at` (timeline seconds)
    /// says which cut, when the same stretch was cut in several places.
    Restore {
        media: MediaId,
        from: f64,
        to: f64,
        #[serde(default)]
        at: Option<f64>,
    },
    /// Sets how loud clips are: decibels, and fades in seconds. What is left
    /// out stays as it is.
    SetLevel {
        clips: Vec<ClipId>,
        #[serde(default)]
        gain: Option<f64>,
        #[serde(default)]
        fade_in: Option<f64>,
        #[serde(default)]
        fade_out: Option<f64>,
        /// Where the playhead is: what has keyframes gets one there. With
        /// none, what is changed stops having any.
        #[serde(default)]
        at: Option<f64>,
    },
    /// Changes where and how clips' pictures are drawn. What is left out
    /// stays as it is; with `reset`, it goes back to filling the frame.
    Place {
        clips: Vec<ClipId>,
        #[serde(default)]
        change: PlacementChange,
        #[serde(default)]
        reset: bool,
        /// As for `SetLevel`.
        #[serde(default)]
        at: Option<f64>,
    },
    /// Changes clips' colours. What is left out stays as it is; with `reset`,
    /// it goes back to as shot.
    Grade {
        clips: Vec<ClipId>,
        #[serde(default)]
        change: GradeChange,
        #[serde(default)]
        reset: bool,
        /// As for `SetLevel`.
        #[serde(default)]
        at: Option<f64>,
    },
    /// Cuts the subjects of images and held frames out of what is behind
    /// them, or with `on` false, puts that back. What is left out stays as
    /// it is.
    CutOut {
        clips: Vec<ClipId>,
        #[serde(default = "yes")]
        on: bool,
        /// As in [`CutOut`].
        #[serde(default)]
        outline: Option<f64>,
        #[serde(default)]
        color: Option<Color>,
    },
    /// Replaces all the zooms of clips. None stays over another: one starts
    /// where the one before it ends.
    SetZooms { clips: Vec<ClipId>, zooms: Vec<Zoom> },
    /// How the pointer is drawn over recordings. What is left out stays as
    /// it is.
    SetCursor { clips: Vec<ClipId>, change: CursorChange },
    /// Sets the pictures of clips on a background, or with `on` false, takes
    /// them off it. What is left out stays as it is.
    Mount {
        clips: Vec<ClipId>,
        #[serde(default = "yes")]
        on: bool,
        #[serde(default)]
        change: MountChange,
    },
    /// Puts the subject of a layer of a thumbnail in front of everything on
    /// it, cut out of a copy, so words can be behind it.
    InFront { clip: ClipId },
    /// Gives clips keyframes at `at` for `props`, as they are then; or with
    /// `on` false, takes them away. Left out, it does whichever changes
    /// something.
    Key {
        clips: Vec<ClipId>,
        props: Vec<Prop>,
        at: f64,
        #[serde(default)]
        on: Option<bool>,
    },
    /// Takes all keyframes for `props` off clips: they stay as they are at
    /// `at`.
    Unkey { clips: Vec<ClipId>, props: Vec<Prop>, at: f64 },
    /// Moves a clip's keyframes at one time to another.
    MoveKeys { clip: ClipId, from: f64, to: f64 },
    /// Sets how clips go on from their keyframes at `at`.
    Ease { clips: Vec<ClipId>, at: f64, ease: Ease },
    /// Replaces all of clips' keyframes for some things; with none given for
    /// one, it goes back to its own value.
    Animate { clips: Vec<ClipId>, changes: Vec<Animation> },
    /// Lays `media` over what is on the timeline at `at`: on the lowest
    /// video track above everything there with room for it, or a new one. It
    /// starts `from` seconds in and runs `length` seconds, or to its end.
    Overlay {
        media: MediaId,
        at: f64,
        #[serde(default)]
        from: Option<f64>,
        #[serde(default)]
        length: Option<f64>,
    },
    /// Puts the whole of `media` on the timeline: at `at`, or after the last
    /// clip. It goes on `track`, or else on the main track of its kind. There
    /// it replaces what it lands on, or with `insert`, everything from there
    /// on moves along. With neither a track nor `insert` it moves and
    /// replaces nothing: pictures go on top, and sound where there is room.
    PlaceMedia {
        media: MediaId,
        #[serde(default)]
        at: Option<f64>,
        #[serde(default)]
        track: Option<TrackId>,
        #[serde(default)]
        insert: bool,
    },
    /// Takes files no clip uses out of the project, with their markers.
    RemoveMedia { media: Vec<MediaId> },
    /// Adds a title over what is on the timeline at `at`, on a track chosen
    /// as for `Overlay`: `style`, then changed by `title` and `change`.
    AddTitle {
        at: f64,
        /// Seconds; [`TITLE_SECS`] when not given.
        #[serde(default)]
        length: Option<f64>,
        #[serde(default)]
        style: TitleStyle,
        #[serde(default)]
        title: Box<TitleChange>,
        #[serde(default)]
        change: PlacementChange,
    },
    /// Changes what titles say or how they look.
    SetTitle { clips: Vec<ClipId>, change: Box<TitleChange> },
    /// Adds a card over what is on the timeline at `at`, on a track chosen
    /// as for `Overlay`: the template's own words, then `card`'s.
    AddCard {
        at: f64,
        /// Seconds; [`TITLE_SECS`] when not given.
        #[serde(default)]
        length: Option<f64>,
        template: Template,
        #[serde(default)]
        card: CardChange,
        /// The script's cue it is for.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cue: Option<CueKey>,
    },
    /// Changes what cards say or how they move.
    SetCard { clips: Vec<ClipId>, change: CardChange },
    /// Adds a scene over what is on the timeline at `at`, on a track chosen
    /// as for `Overlay`.
    AddScene {
        at: f64,
        length: f64,
        scene: Box<Scene>,
        /// The script's cue it is for.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cue: Option<CueKey>,
    },
    /// Changes a scene's layers, or how it comes on.
    SetScene { clip: ClipId, change: Box<SceneChange> },
    /// Changes how all the project's cards look, or with `clips`, how those
    /// do from then on, whatever the others do. With `shared`, those look
    /// like the rest again.
    SetLook {
        #[serde(default)]
        clips: Vec<ClipId>,
        #[serde(default)]
        change: CardLookChange,
        #[serde(default)]
        shared: bool,
    },
    /// Sets how clips come on at their start, or go off at their end; `None`
    /// is all at once. Where two clips meet there is one transition between
    /// them, set from either side.
    SetTransition {
        clips: Vec<ClipId>,
        edge: edit::Edge,
        #[serde(default)]
        transition: Option<NewTransition>,
    },
    /// Changes how fast clips play, in times normal speed, and whether
    /// backwards. What is left out stays as it is. They play the same part
    /// of their media, so they get longer or shorter: with `ripple`, what
    /// follows moves along on every track, and without, a longer clip stops
    /// where the next one starts.
    SetSpeed {
        clips: Vec<ClipId>,
        #[serde(default)]
        speed: Option<f64>,
        #[serde(default)]
        reverse: Option<bool>,
        #[serde(default = "yes")]
        ripple: bool,
    },
    /// Holds the frame on screen at `at` for `length` seconds
    /// ([`FREEZE_SECS`] when not given) and then plays on: `clip`'s, or that
    /// of the topmost video there.
    Freeze {
        at: f64,
        #[serde(default)]
        length: Option<f64>,
        #[serde(default)]
        clip: Option<ClipId>,
    },
    /// Puts copies of clips at timeline time `at`, spaced as they were. They
    /// replace what is there, or with `insert`, everything from there on
    /// moves along to make room.
    Paste { clips: Vec<Copied>, at: f64, insert: bool },
    /// Sets the size of the project's picture and its frame rate. Clips keep
    /// their times, and their places as parts of the frame.
    SetFormat { width: u32, height: u32, rate: Rate },
    /// Brings the subtitles in line with what is said, as worked out by
    /// [`subtitles::update`], adding their track when there is none. With
    /// `fresh`, the lines there now all go first.
    Subtitles {
        add: Vec<NewLine>,
        #[serde(default)]
        remove: Vec<ClipId>,
        /// Lines to end sooner: when, in seconds.
        #[serde(default)]
        ends: Vec<(ClipId, f64)>,
        /// Speech to leave without lines.
        #[serde(default)]
        skip: Vec<Stretch>,
        #[serde(default)]
        fresh: bool,
    },
    /// Splits a subtitle after its first `words` words, at `at` or else as
    /// far through it as they are.
    SplitSubtitle {
        clip: ClipId,
        words: usize,
        #[serde(default)]
        at: Option<f64>,
    },
    /// Changes what subtitles say.
    WordSubtitles { lines: Vec<(ClipId, String)> },
    /// Whether each word of the subtitles is coloured as it is said. `words`
    /// are those of lines that don't have theirs yet, as found by
    /// [`subtitles::missing_words`].
    ColourWords {
        on: bool,
        #[serde(default)]
        words: Vec<(ClipId, Vec<SaidWord>)>,
    },
    /// Makes one line of subtitles that follow each other.
    JoinSubtitles { clips: Vec<ClipId> },
    /// Adds an empty track: video above the others, audio below.
    AddTrack { track: TrackKind },
    /// Removes a track and what is on it.
    RemoveTrack { track: TrackId },
    /// Adds an empty timeline for a vertical video and opens it. Without a
    /// name it gets a number.
    AddShort { name: Option<String> },
    /// Makes a short from parts of the full video, in the order they are
    /// to play, and opens it: a copy of what is there but for subtitles
    /// and scenes, framed for the short. Times are timeline seconds.
    MakeShort {
        ranges: Vec<(f64, f64)>,
        #[serde(default)]
        name: Option<String>,
    },
    /// Fits footage to a frame of another shape, in place of where it was
    /// put and how that changed.
    Frame { clips: Vec<ClipId>, framing: Framing },
    /// Has footage fill the frame and the part shown go with a face, in
    /// place of where it was put and how that changed.
    Follow { faces: Vec<FacePath> },
    /// Adds a thumbnail and opens it: a copy of the thumbnail `like`, or else
    /// the frame at `at` seconds, of `media`'s own time or without that on the
    /// open timeline. With none of them it is blank.
    MakeThumbnail {
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        at: Option<f64>,
        #[serde(default)]
        media: Option<MediaId>,
        #[serde(default)]
        like: Option<ShortId>,
    },
    /// Has a clip that holds a frame of a video hold the one at `at`, seconds
    /// of the video's own time.
    PickFrame { clip: ClipId, at: f64 },
    /// Puts a track, with all on it, at `index` from the top.
    MoveTrack { track: TrackId, index: usize },
    RenameShort { short: ShortId, name: String },
    /// Takes a short off with all on its timeline. The full video opens if
    /// it was open.
    RemoveShort { short: ShortId },
    /// Renames a track, or turns its switches on or off.
    SetTrack {
        track: TrackId,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        muted: Option<bool>,
        #[serde(default)]
        hidden: Option<bool>,
        #[serde(default)]
        locked: Option<bool>,
        /// As [`Track::duck`].
        #[serde(default)]
        duck: Option<f64>,
    },
}

/// A [`Transition`] as asked for.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewTransition {
    pub kind: TransitionKind,
    /// Seconds; [`TRANSITION_SECS`] when not given.
    #[serde(default)]
    pub length: Option<f64>,
    #[serde(default)]
    pub direction: Direction,
    /// Black when not given.
    #[serde(default)]
    pub color: Option<Color>,
}

fn yes() -> bool {
    true
}

/// One thing's keyframes, as asked for.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Animation {
    pub prop: Prop,
    pub keys: Vec<NewKey>,
}

/// A keyframe as asked for: `at` in seconds from its clip's start, so it
/// goes wherever the clip does.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct NewKey {
    pub at: f64,
    pub value: f64,
    #[serde(default)]
    pub ease: Ease,
}

/// Changes to a [`Placement`], in its units.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PlacementChange {
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub scale: Option<f64>,
    pub rotation: Option<f64>,
    pub opacity: Option<f64>,
    pub crop: CropChange,
}

/// The sides of a [`Crop`] to change.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CropChange {
    pub left: Option<f64>,
    pub top: Option<f64>,
    pub right: Option<f64>,
    pub bottom: Option<f64>,
}

impl PlacementChange {
    fn values(&self) -> Vec<(Prop, f64)> {
        let CropChange { left, top, right, bottom } = self.crop;
        let all = [self.x, self.y, self.scale, self.rotation, self.opacity, left, top, right, bottom];
        Prop::PICTURE.into_iter().zip(all).filter_map(|(p, v)| Some((p, v?))).collect()
    }

    fn of(&self, p: Placement) -> Placement {
        Placement {
            x: self.x.unwrap_or(p.x),
            y: self.y.unwrap_or(p.y),
            scale: self.scale.unwrap_or(p.scale),
            rotation: self.rotation.unwrap_or(p.rotation),
            opacity: self.opacity.unwrap_or(p.opacity),
            crop: Crop {
                left: self.crop.left.unwrap_or(p.crop.left),
                top: self.crop.top.unwrap_or(p.crop.top),
                right: self.crop.right.unwrap_or(p.crop.right),
                bottom: self.crop.bottom.unwrap_or(p.crop.bottom),
            },
            backdrop: p.backdrop,
        }
    }
}

/// A clip as copied, and the track it was on. It is pasted there, or on the
/// first track of the same kind when that one is gone.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Copied {
    pub track: TrackId,
    pub kind: TrackKind,
    pub clip: Clip,
}

#[derive(Debug)]
pub enum SessionError {
    Edit(EditError),
    Store(StoreError),
    /// The edit makes sense but has nothing to act on.
    Nothing(&'static str),
    /// What it needs isn't there any more.
    Missing(&'static str),
    UnknownChangeset(u64),
    /// It would change something on this track, which is locked.
    Locked(String),
    /// A proposal no longer fits the project, so nothing was applied.
    Conflict { label: String, error: Box<SessionError> },
}

impl std::fmt::Display for SessionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SessionError::Edit(e) => e.fmt(f),
            SessionError::Store(e) => e.fmt(f),
            SessionError::Nothing(why) | SessionError::Missing(why) => f.write_str(why),
            SessionError::Locked(track) => write!(f, "{track} is locked"),
            SessionError::UnknownChangeset(id) => write!(f, "no changeset {id}"),
            SessionError::Conflict { label, error } => write!(f, "\"{label}\" no longer fits the project: {error}"),
        }
    }
}

impl std::error::Error for SessionError {}

impl From<EditError> for SessionError {
    fn from(e: EditError) -> Self {
        SessionError::Edit(e)
    }
}

impl From<StoreError> for SessionError {
    fn from(e: StoreError) -> Self {
        SessionError::Store(e)
    }
}

/// The UI's view of the session, sent after every change.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot<'a> {
    /// Changes when a different project is opened or started, so the UI can
    /// drop state (like the selection) that belonged to the old one.
    pub session: u64,
    pub project: &'a Project,
    pub path: Option<&'a Path>,
    pub dirty: bool,
    pub undo: Option<&'a str>,
    pub redo: Option<&'a str>,
    /// Proposed changes waiting for the user.
    pub changesets: &'a [Changeset],
    /// What cuts took out, to bring back.
    pub cuts: Vec<edit::Cut>,
}

/// How the project would be with proposals applied.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    pub project: Project,
    /// The proposal couldn't be shown without the ones before it.
    pub with_earlier: bool,
}

/// Where imported files go.
enum Destination {
    /// After the last clip.
    End,
    /// Over what is on the timeline from then on, in seconds.
    Over(f64),
    /// Only into the project.
    Project,
}

/// Ops built up against a scratch copy, so later steps of one edit see the
/// earlier ones. The ops are then applied to the real project in one go.
struct Draft {
    project: Project,
    ops: Vec<Op>,
}

impl Draft {
    fn new(project: &Project) -> Self {
        Self { project: project.clone(), ops: Vec::new() }
    }

    fn apply(&mut self, ops: impl IntoIterator<Item = Op>) -> Result<(), EditError> {
        let ops: Vec<Op> = ops.into_iter().collect();
        self.project.apply_all(ops.clone())?;
        self.ops.extend(ops);
        Ok(())
    }

    /// Adds a track at `index` and returns its id.
    fn add_track(&mut self, kind: TrackKind, name: String, index: usize) -> Result<TrackId, EditError> {
        let op = edit::add_track(&self.project, kind, name, index);
        let Op::AddTrack { track, .. } = &op else { unreachable!("add_track builds AddTrack") };
        let id = track.id;
        self.apply([op])?;
        Ok(id)
    }

    /// The project's media for `file`, added unless it has it already.
    fn add_file(&mut self, file: &Probe) -> Result<MediaId, EditError> {
        let existing = self.project.media.values().find(|m| {
            m.path == file.path && m.duration == file.duration && m.has_video == file.has_video && m.has_audio == file.has_audio
        });
        if let Some(m) = existing {
            return Ok(m.id);
        }
        let mut op = edit::add_media(&self.project, file.path.clone(), file.duration, file.has_video, file.has_audio);
        let Op::AddMedia { media } = &mut op else { unreachable!("add_media builds AddMedia") };
        media.still = file.still;
        media.aspect = Some(file.aspect).filter(|a| a.is_finite() && *a > 0.0);
        let id = media.id;
        self.apply([op])?;
        Ok(id)
    }

    /// The main track of `kind`, added (video at the top, audio at the
    /// bottom) when there is none.
    fn first_track(&mut self, kind: TrackKind) -> Result<TrackId, EditError> {
        if let Some(t) = edit::main_track(&self.project, kind) {
            return Ok(t.id);
        }
        let index = if kind == TrackKind::Video { edit::top(&self.project) } else { self.project.tracks.len() };
        self.add_track(kind, next_track_name(&self.project, kind), index)
    }

    /// The first audio track that can be heard and has room between `start`
    /// and `end`, or a new one.
    fn track_to_hear(&mut self, start: Time, end: Time) -> Result<TrackId, EditError> {
        let free = |t: &&Track| t.kind == TrackKind::Audio && !t.locked && !t.muted && t.clips.iter().all(|c| c.end() <= start || c.start >= end);
        match self.project.tracks.iter().find(free) {
            Some(t) => Ok(t.id),
            None => self.add_track(TrackKind::Audio, next_track_name(&self.project, TrackKind::Audio), self.project.tracks.len()),
        }
    }
}

/// "V2", "A3": one more than the tracks of that kind already there.
fn next_track_name(project: &Project, kind: TrackKind) -> String {
    let prefix = if kind == TrackKind::Video { "V" } else { "A" };
    let count = project.tracks.iter().filter(|t| t.kind == kind && t.subtitles.is_none()).count();
    format!("{prefix}{}", count + 1)
}

/// `secs` on the nearest frame boundary.
pub(super) fn snap(secs: f64, rate: Rate) -> Time {
    let frames = (secs.max(0.0) * rate.fps()).round() as i64;
    Time::from_frames(frames, rate)
}

/// A new, empty project: default settings, one video and one audio track.
pub fn blank_project() -> Project {
    let mut project = Project::default();
    let video = edit::add_track(&project, TrackKind::Video, "V1", 0);
    project.apply(video).expect("a track adds to an empty project");
    let audio = edit::add_track(&project, TrackKind::Audio, "A1", 1);
    project.apply(audio).expect("a second track adds");
    project
}

/// Where a project chosen in a save dialog goes: its folder name always ends
/// in `.montague`.
pub fn project_dir(path: &Path) -> PathBuf {
    if path.extension().is_some_and(|e| e == PROJECT_EXTENSION) {
        path.to_path_buf()
    } else {
        let mut name = path.as_os_str().to_owned();
        name.push(".");
        name.push(PROJECT_EXTENSION);
        PathBuf::from(name)
    }
}

/// See [`Session::version`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Version {
    session: u64,
    state: u64,
    on: Option<ShortId>,
}

/// A save in progress: see [`Session::prepare_save`].
pub struct PendingSave {
    pub dir: PathBuf,
    project: Project,
    version: Version,
}

impl PendingSave {
    pub fn write(&self) -> Result<(), SessionError> {
        store::save(&self.project, &self.dir)?;
        Ok(())
    }

    /// Saves the added fonts it uses with it.
    pub fn write_fonts(&self, fonts: &crate::fonts::Fonts) -> Result<(), String> {
        fonts.save(&self.project, &self.dir)
    }
}

pub struct Session {
    id: u64,
    project: Project,
    history: History,
    path: Option<PathBuf>,
    /// Identifies the project's current state: a new number for every edit,
    /// and the earlier number back on undo. Dirty is "not the saved state".
    state: u64,
    next_state: u64,
    undo_states: Vec<u64>,
    redo_states: Vec<u64>,
    saved: Option<u64>,
    changesets: Vec<Changeset>,
    next_id: u64,
    /// What was last typed into, and when: more typing soon after joins the
    /// same undo step.
    typing: Option<(Typed, Instant)>,
}

/// Something changed bit by bit, as by typing or by dragging a slider.
#[derive(Clone, Debug, PartialEq)]
enum Typed {
    Script(ScriptId),
    /// These titles, in these ways.
    Titles(Vec<ClipId>, TitleChange),
    /// These cards, in these ways.
    Cards(Vec<ClipId>, CardChange),
    /// How these cards look, or all of them when there are none.
    Look(Vec<ClipId>, CardLookChange),
    /// The background of these clips, in these ways.
    Mount(Vec<ClipId>, MountChange),
    /// This scene, in these ways.
    Scene(ClipId, SceneChange),
    /// Where these clips are, or with true, what they show.
    Nudged(Vec<ClipId>, bool),
}

impl Typed {
    /// Whether `next` carries on with the same change.
    fn goes_on(&self, next: &Typed) -> bool {
        match (self, next) {
            (Typed::Script(a), Typed::Script(b)) => a == b,
            (Typed::Nudged(..), Typed::Nudged(..)) => self == next,
            (Typed::Titles(a, was), Typed::Titles(b, is)) => a == b && was.same_fields(is),
            (Typed::Cards(a, was), Typed::Cards(b, is)) => a == b && was.same_fields(is),
            (Typed::Look(a, was), Typed::Look(b, is)) => a == b && was.same_fields(is),
            (Typed::Mount(a, was), Typed::Mount(b, is)) => a == b && was.same_fields(is),
            (Typed::Scene(a, was), Typed::Scene(b, is)) => a == b && was.same_fields(is),
            _ => false,
        }
    }
}

/// Typing within this long of the last change is the same
/// undo step.
const TYPING_STEP: Duration = Duration::from_secs(2);

impl Default for Session {
    fn default() -> Self {
        Self::with_project(blank_project(), None)
    }
}

impl Session {
    fn with_project(project: Project, path: Option<PathBuf>) -> Self {
        static SESSIONS: AtomicU64 = AtomicU64::new(1);
        Self {
            id: SESSIONS.fetch_add(1, Ordering::Relaxed),
            project,
            history: History::default(),
            path,
            state: 0,
            next_state: 1,
            undo_states: Vec::new(),
            redo_states: Vec::new(),
            saved: Some(0),
            changesets: Vec::new(),
            next_id: 1,
            typing: None,
        }
    }

    pub fn project(&self) -> &Project {
        &self.project
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn dirty(&self) -> bool {
        self.saved != Some(self.state)
    }

    pub fn snapshot(&self) -> Snapshot<'_> {
        Snapshot {
            session: self.id,
            project: &self.project,
            path: self.path(),
            dirty: self.dirty(),
            undo: self.history.undo_label(),
            redo: self.history.redo_label(),
            changesets: &self.changesets,
            cuts: edit::cuts(&self.project),
        }
    }

    pub fn open(dir: &Path) -> Result<Self, SessionError> {
        // Accept the project file itself as well as its folder.
        let dir = if dir.file_name().is_some_and(|n| n == store::PROJECT_FILE) {
            dir.parent().unwrap_or(dir)
        } else {
            dir
        };
        let project = store::load(dir)?;
        Ok(Self::with_project(project, Some(dir.to_path_buf())))
    }

    /// Fills in the shapes of pictures imported before they were kept.
    /// `probe` gives a file's, if it can be read. Not an edit: there is
    /// nothing to undo or save.
    pub fn fill_shapes(&mut self, probe: impl Fn(&Path) -> Option<f64>) {
        for media in self.project.media.values_mut().filter(|m| m.has_video && m.aspect.is_none()) {
            media.aspect = probe(&media.path);
        }
    }

    /// A project brought back from a recovered copy. It belongs at `origin`
    /// but hasn't been saved there, so it starts out with unsaved changes.
    pub fn recovered(project: Project, origin: Option<PathBuf>) -> Self {
        let mut session = Self::with_project(project, origin);
        session.saved = None;
        session
    }

    /// Which session this is. A new or opened project is a new session.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Identifies this session and the project's state in it: equal versions
    /// mean an identical project, with the same timeline open.
    pub fn version(&self) -> Version {
        Version { session: self.id, state: self.state, on: self.project.on }
    }

    /// Opens the timeline of `short`, or the full video's. Not an edit: there
    /// is nothing to undo or save.
    pub fn open_timeline(&mut self, short: Option<ShortId>) -> Result<(), SessionError> {
        self.project.open(short)?;
        self.typing = None;
        Ok(())
    }

    /// Saves to `to` (Save As), or where it was last saved. Returns where.
    pub fn save(&mut self, to: Option<&Path>) -> Result<PathBuf, SessionError> {
        let save = self.prepare_save(to)?;
        save.write()?;
        self.finish_save(&save);
        Ok(save.dir)
    }

    /// The first step of a save, taken with the session at hand: a copy of
    /// the project and where it goes. Writing it doesn't need the session,
    /// so edits needn't wait for the disk.
    pub fn prepare_save(&self, to: Option<&Path>) -> Result<PendingSave, SessionError> {
        let dir = match to {
            Some(p) => project_dir(p),
            None => self.path.clone().ok_or(SessionError::Nothing("the project hasn't been saved anywhere yet"))?,
        };
        Ok(PendingSave { dir, project: self.project.clone(), version: self.version() })
    }

    /// Records a written save. The project counts as saved only in the state
    /// that was written; edits made during the write keep it dirty. Ignored
    /// if another project was opened meanwhile.
    pub fn finish_save(&mut self, save: &PendingSave) {
        if save.version.session == self.id {
            self.path = Some(save.dir.clone());
            self.saved = Some(save.version.state);
        }
    }

    fn commit(&mut self, label: &str, ops: Vec<Op>) -> Result<(), SessionError> {
        self.commit_on(self.project.on, label, ops)
    }

    /// Applies `ops` to the timeline `on`, which opens.
    fn commit_on(&mut self, on: Option<ShortId>, label: &str, ops: Vec<Op>) -> Result<(), SessionError> {
        if ops.is_empty() {
            return Ok(());
        }
        self.typing = None;
        self.history.apply(&mut self.project, Transaction { label: label.into(), on, ops })?;
        self.undo_states.push(self.state);
        self.redo_states.clear();
        self.state = self.next_state;
        self.next_state += 1;
        self.rebase_changesets();
        Ok(())
    }

    /// Returns the label of what was undone.
    pub fn undo(&mut self) -> Option<String> {
        self.typing = None;
        let label = self.history.undo(&mut self.project)?;
        self.redo_states.push(self.state);
        self.state = self.undo_states.pop().expect("one state per undo step");
        self.rebase_changesets();
        Some(label)
    }

    pub fn redo(&mut self) -> Option<String> {
        self.typing = None;
        let label = self.history.redo(&mut self.project)?;
        self.undo_states.push(self.state);
        self.state = self.redo_states.pop().expect("one state per redo step");
        self.rebase_changesets();
        Some(label)
    }

    /// Adds the files to the end of the timeline: video (with its sound) on
    /// the lowest video track, sound-only files on the first audio track. A
    /// file already in the project is reused. The first video into an empty
    /// timeline sets the project's size and frame rate; a still leaves them.
    pub fn import(&mut self, files: &[Probe]) -> Result<(), SessionError> {
        self.import_files(files, Destination::End)
    }

    /// Adds the files with their pictures laid over what is on the timeline,
    /// one after another from `at` seconds on. Files with only sound go
    /// where [`Session::import`] puts them.
    pub fn import_on_top(&mut self, files: &[Probe], at: f64) -> Result<(), SessionError> {
        self.import_files(files, Destination::Over(at))
    }

    /// Adds the files to the project, without putting them on the timeline.
    pub fn import_unplaced(&mut self, files: &[Probe]) -> Result<(), SessionError> {
        self.import_files(files, Destination::Project)
    }

    /// Adds sound recorded while the timeline played, where it was spoken: on
    /// the first audio track with room that can be heard, or a new one. `at`
    /// is the timeline second recording started from, and `lead` how far into
    /// the file that is.
    pub fn add_take(&mut self, file: &Probe, at: f64, lead: f64) -> Result<ClipId, SessionError> {
        if !(at.is_finite() && lead.is_finite()) || at > 1e6 {
            return Err(SessionError::Nothing("times must be seconds on a timeline"));
        }
        if self.project.on_thumbnail() {
            return Err(SessionError::Nothing("a thumbnail has no sound"));
        }
        let mut draft = Draft::new(&self.project);
        let rate = draft.project.settings.rate;
        let start = snap(at, rate);
        // The clip starts on a frame, and the sound stays where it was.
        let source_in = Time::from_secs_f64(lead - at) + start;
        let (start, source_in) = if source_in < Time::ZERO {
            // Nothing was heard yet at `at`.
            let start = Time::from_frames(((start - source_in).0 + rate.frame().0 - 1) / rate.frame().0, rate);
            (start, Time::from_secs_f64(lead - at) + start)
        } else {
            (start, source_in)
        };
        let duration = Time::from_frames((file.duration - source_in).frames(rate), rate);
        if duration <= Time::ZERO {
            return Err(SessionError::Nothing("the recording is too short to use"));
        }
        let media = draft.add_file(file)?;
        let track = draft.track_to_hear(start, start + duration)?;
        let Op::AddClip { clip, .. } = edit::append(&draft.project, track, media)? else { unreachable!("append builds AddClip") };
        let id = clip.id;
        draft.apply([Op::AddClip { track, clip: Clip { start, source_in, duration, ..clip } }])?;
        self.commit("Record Voice-over", draft.ops)?;
        Ok(id)
    }

    /// Adds a recording of the screen at the end of the timeline, and the
    /// `voice` recorded with it on an audio track beneath. The clips stop at
    /// second `until` of it; the files may go on. A screen's shape isn't
    /// often a video's, so unlike an import it leaves the project's size, and
    /// it is set on a background. `zooms` are those it starts with.
    pub fn add_recording(&mut self, screen: &Probe, voice: Option<&Probe>, until: f64, zooms: &[Zoom]) -> Result<(), SessionError> {
        if !until.is_finite() {
            return Err(SessionError::Nothing("times must be seconds on a timeline"));
        }
        if self.project.on_thumbnail() {
            let files: Vec<Probe> = [Some(screen), voice].into_iter().flatten().cloned().collect();
            return self.import_unplaced(&files);
        }
        let mut draft = Draft::new(&self.project);
        let empty = draft.project.tracks.iter().all(|t| t.clips.is_empty());
        if empty && !self.project.settings.chosen {
            let settings = Settings { rate: Rate::from_fps(screen.fps), ..draft.project.settings.clone() };
            draft.apply([Op::SetSettings { settings }])?;
        }
        let rate = draft.project.settings.rate;
        let cut = |file: &Probe, end: Time| Time::from_frames(file.duration.min(end).frames(rate), rate);
        let media = draft.add_file(screen)?;
        let track = draft.first_track(TrackKind::Video)?;
        let Op::AddClip { clip, .. } = edit::append(&draft.project, track, media)? else { unreachable!("append builds AddClip") };
        let start = clip.start;
        let duration = cut(screen, Time::from_secs_f64(until));
        if duration <= Time::ZERO {
            return Err(SessionError::Nothing("the recording is too short to use"));
        }
        draft.apply([Op::AddClip { track, clip: Clip { start, duration, zooms: zoom::settled(zooms), mount: Some(Mount::default()), ..clip } }])?;
        if let Some(voice) = voice {
            let media = draft.add_file(voice)?;
            let length = cut(voice, duration);
            let track = draft.track_to_hear(start, start + length)?;
            if length > Time::ZERO {
                let Op::AddClip { clip, .. } = edit::append(&draft.project, track, media)? else { unreachable!("append builds AddClip") };
                draft.apply([Op::AddClip { track, clip: Clip { start, duration: length, ..clip } }])?;
            }
        }
        self.commit("Record Screen", draft.ops)
    }

    /// Reads media from other files, such as where they have moved to. The
    /// first must have all its clips use; others that don't are left alone.
    /// Returns how many changed.
    pub fn relink(&mut self, files: &[(MediaId, Probe)]) -> Result<usize, SessionError> {
        let mut draft = Draft::new(&self.project);
        for (i, (id, file)) in files.iter().enumerate() {
            let old = self.project.media.get(id).ok_or(EditError::UnknownMedia(*id))?;
            let clips = || self.project.all_tracks().flat_map(|t| t.clips.iter().map(move |c| (t.kind, c))).filter(|(_, c)| c.media == *id);
            let why = if file.still != old.still {
                Some("one is a still image and the other isn't")
            } else if !file.has_video && clips().any(|(kind, _)| kind == TrackKind::Video) {
                Some("that file has no picture, and clips show one")
            } else if !file.has_audio && clips().any(|(kind, c)| kind == TrackKind::Audio || (c.sound && self.project.has_sound(c))) {
                Some("that file has no sound, and clips play some")
            } else if !file.still && clips().any(|(_, c)| c.source_out() > file.duration) {
                Some("that file is too short for the clips made from it")
            } else if self.project.markers.iter().any(|m| m.media == *id && m.at > file.duration) {
                Some("that file is too short for the markers in it")
            } else if file.duration <= Time::ZERO || !(file.has_video || file.has_audio) {
                Some("there is nothing to play in that file")
            } else {
                None
            };
            match why {
                Some(why) if i == 0 => return Err(SessionError::Nothing(why)),
                Some(_) => continue,
                None => {}
            }
            let media = Media {
                id: *id,
                path: file.path.clone(),
                duration: file.duration,
                has_video: file.has_video,
                has_audio: file.has_audio,
                still: file.still,
                aspect: Some(file.aspect).filter(|a| a.is_finite() && *a > 0.0),
            };
            if media != *old {
                draft.apply([Op::SetMedia { media }])?;
            }
        }
        let changed = draft.ops.len();
        if changed > 0 {
            self.commit("Find Media", draft.ops)?;
        }
        Ok(changed)
    }

    fn import_files(&mut self, files: &[Probe], mut into: Destination) -> Result<(), SessionError> {
        if files.is_empty() {
            return Ok(());
        }
        if self.project.on_thumbnail() && matches!(into, Destination::End) {
            into = Destination::Over(thumbnail::MOMENT);
        }
        let mut draft = Draft::new(&self.project);
        // The first video sets the format, until something depends on it or
        // the user does.
        let empty = draft.project.tracks.iter().all(|t| t.clips.is_empty())
            && !(matches!(into, Destination::Project) && draft.project.media.values().any(|m| m.has_video && !m.still));
        if empty && !self.project.settings.chosen && let Some(first) = files.iter().find(|f| f.has_video && !f.still) {
            let settings = Settings {
                width: first.width.max(1),
                height: first.height.max(1),
                rate: Rate::from_fps(first.fps),
                ..draft.project.settings.clone()
            };
            draft.apply([Op::SetSettings { settings }])?;
        }
        for file in files {
            let media = draft.add_file(file)?;
            match &mut into {
                Destination::Project => continue,
                Destination::Over(at) if file.has_video => {
                    let ops = overlay(&draft.project, media, *at, None, None)?;
                    draft.apply(ops)?;
                    *at += file.duration.as_secs_f64();
                    continue;
                }
                _ => {}
            }
            let kind = if file.has_video { TrackKind::Video } else { TrackKind::Audio };
            let track = draft.first_track(kind)?;
            let clip = edit::append(&draft.project, track, media)?;
            draft.apply([clip])?;
        }
        if draft.ops.is_empty() {
            // All there already.
            return Ok(());
        }
        self.commit("Import", thumbnail::layered(&self.project, draft.ops, false)?)
    }

    pub fn edit(&mut self, edit: &Edit) -> Result<(), SessionError> {
        let (label, ops) = edit_ops(&self.project, edit)?;
        match edit {
            Edit::SetTitle { .. } | Edit::SetCard { .. } | Edit::SetLook { .. } | Edit::SetScene { .. } | Edit::Mount { .. } | Edit::SetZooms { .. } | Edit::SetCursor { .. } if ops.is_empty() => Ok(()),
            Edit::SetTitle { clips, change } => self.type_into(Typed::Titles(clips.clone(), (**change).clone()), label, ops),
            Edit::SetCard { clips, change } => self.type_into(Typed::Cards(clips.clone(), change.clone()), label, ops),
            Edit::Mount { clips, on: true, change } if *change != MountChange::default() => self.type_into(Typed::Mount(clips.clone(), *change), label, ops),
            Edit::Nudge { clips, slip, .. } => self.type_into(Typed::Nudged(clips.clone(), *slip), label, ops),
            Edit::SetScene { clip, change } => self.type_into(Typed::Scene(*clip, (**change).clone()), label, ops),
            Edit::SetLook { clips, change, shared: false } if change.style.is_none() && *change != CardLookChange::default() => {
                self.type_into(Typed::Look(clips.clone(), change.clone()), label, ops)
            }
            _ => self.commit(label, ops),
        }
    }

    /// Makes an edit, and another worked out from the project as that leaves
    /// it, as one undo step.
    pub fn edit_then(&mut self, edit: &Edit, then: impl FnOnce(&Project) -> Option<Edit>) -> Result<(), SessionError> {
        let (label, ops) = edit_ops(&self.project, edit)?;
        let mut draft = Draft::new(&self.project);
        draft.apply(ops)?;
        if let Some(next) = then(&draft.project) {
            let (_, ops) = edit_ops(&draft.project, &next)?;
            draft.apply(ops)?;
        }
        self.commit(label, draft.ops)
    }

    /// Applies `ops`, which change `what`. Changes to it that follow each
    /// other quickly are one undo step, so the UI can send them as the user
    /// makes them. Every one must replace the same things as a whole.
    fn type_into(&mut self, what: Typed, label: &str, ops: Vec<Op>) -> Result<(), SessionError> {
        let now = Instant::now();
        let joins = self.typing.as_ref().is_some_and(|(last, at)| last.goes_on(&what) && now.duration_since(*at) < TYPING_STEP)
            && self.history.undo_label() == Some(label)
            && !self.history.can_redo();
        if joins {
            self.history.amend_last(&mut self.project, ops)?;
            // A new state (it differs from the saved one), but undo still
            // goes back to before the typing started.
            self.state = self.next_state;
            self.next_state += 1;
            self.rebase_changesets();
        } else {
            self.commit(label, ops)?;
        }
        self.typing = Some((what, now));
        Ok(())
    }

    /// Adds a script at the end of the list and returns its id.
    pub fn add_script(&mut self, name: &str, source: &str) -> Result<ScriptId, SessionError> {
        let script = ScriptDoc { id: ScriptId(self.project.new_id()), name: name.into(), source: source.into() };
        let id = script.id;
        self.commit("New Script", vec![Op::AddScript { index: self.project.scripts.len(), script }])?;
        Ok(id)
    }

    pub fn rename_script(&mut self, id: ScriptId, name: &str) -> Result<(), SessionError> {
        let old = self.project.script(id).ok_or(EditError::UnknownScript(id))?;
        if old.name == name {
            return Ok(());
        }
        let script = ScriptDoc { name: name.into(), ..old.clone() };
        self.commit("Rename Script", vec![Op::SetScript { script }])
    }

    pub fn remove_script(&mut self, id: ScriptId) -> Result<(), SessionError> {
        self.project.script(id).ok_or(EditError::UnknownScript(id))?;
        self.commit("Delete Script", vec![Op::RemoveScript { id }])
    }

    /// Replaces a script's text. Changes that follow each other quickly are
    /// one undo step, so the editor can send its text as the user types.
    pub fn type_script(&mut self, id: ScriptId, source: &str) -> Result<(), SessionError> {
        let old = self.project.script(id).ok_or(EditError::UnknownScript(id))?;
        if old.source == source {
            return Ok(());
        }
        let ops = vec![Op::SetScript { script: ScriptDoc { source: source.into(), ..old.clone() } }];
        self.type_into(Typed::Script(id), TYPING_LABEL, ops)
    }

    pub fn changesets(&self) -> &[Changeset] {
        &self.changesets
    }

    /// Starts a changeset for `author` to propose into, for the timeline open
    /// now.
    pub fn open_changeset(&mut self, title: &str, author: &str) -> u64 {
        self.open_changeset_on(self.project.on, title, author).expect("it is open")
    }

    /// Starts a changeset for the timeline `on`, whichever is open.
    pub fn open_changeset_on(&mut self, on: Option<ShortId>, title: &str, author: &str) -> Result<u64, SessionError> {
        let mut project = self.project.clone();
        project.open(on)?;
        let id = self.next_id;
        self.next_id += 1;
        self.changesets.push(Changeset::new(id, title, author, &project, self.state));
        Ok(id)
    }

    fn changeset(&self, id: u64) -> Result<&Changeset, SessionError> {
        self.changesets.iter().find(|c| c.id == id).ok_or(SessionError::UnknownChangeset(id))
    }

    /// The project as it would be with changeset `id` applied: what its
    /// author sees and proposes against. Proposals that no longer fit are
    /// left out.
    pub fn staged(&self, id: u64) -> Result<&Project, SessionError> {
        Ok(&self.changeset(id)?.staged)
    }

    /// The project as changeset `id` would leave it, or as just one of its
    /// proposals would, to show before applying. A proposal that builds on
    /// earlier ones (naming a clip they make) is shown with them.
    pub fn preview(&self, id: u64, proposal: Option<u64>) -> Result<Preview, SessionError> {
        let changeset = self.changeset(id)?;
        let Some(proposal) = proposal else { return Ok(Preview { project: changeset.staged.clone(), with_earlier: false }) };
        let last = changeset.proposals.iter().position(|p| p.id == proposal).ok_or(SessionError::Nothing("that proposal is gone"))?;
        let upto = &changeset.proposals[..=last];
        match self.with_proposals(changeset.on, &upto[last..]) {
            Ok(draft) => Ok(Preview { project: draft.project, with_earlier: false }),
            Err(_) => Ok(Preview { project: self.with_proposals(changeset.on, upto)?.project, with_earlier: true }),
        }
    }

    /// `proposals` worked out again on the project's timeline `on`, without
    /// any others.
    fn with_proposals<'a>(&self, on: Option<ShortId>, proposals: impl IntoIterator<Item = &'a Proposal>) -> Result<Draft, SessionError> {
        let mut draft = Draft::new(&self.project);
        draft.apply([Op::Open { short: on }])?;
        for p in proposals {
            let conflict = |error: SessionError| SessionError::Conflict { label: p.label.clone(), error: Box::new(error) };
            match intent_ops(&draft.project, p.on, &p.intent, &p.made) {
                Ok(ops) => draft.apply(ops).map_err(|e| conflict(e.into()))?,
                Err(SessionError::Nothing(_)) => {}
                Err(e) => return Err(conflict(e)),
            }
        }
        Ok(draft)
    }

    /// Adds a proposal to changeset `id`, checked against the project with
    /// the changeset's earlier proposals applied. Returns the proposal's id.
    pub fn propose(&mut self, id: u64, label: &str, intent: Intent) -> Result<u64, SessionError> {
        let proposal = self.next_id;
        let changeset = self.changesets.iter_mut().find(|c| c.id == id).ok_or(SessionError::UnknownChangeset(id))?;
        changeset.propose(proposal, label, intent)?;
        self.next_id += 1;
        Ok(proposal)
    }

    /// Applies changeset `id` as one undo step, all of it or only the
    /// proposals in `only`, and closes it. If a chosen proposal no longer
    /// fits the project, nothing is applied and the changeset stays open.
    /// Proposals with nothing left to do (say, the user already cut that
    /// part) are skipped.
    pub fn apply_changeset(&mut self, id: u64, only: Option<&[u64]>) -> Result<(), SessionError> {
        let changeset = self.changeset(id)?;
        // Naming every proposal is the same as naming none.
        let only = only.filter(|only| !changeset.proposals.iter().all(|p| only.contains(&p.id)));
        let chosen = |p: &&Proposal| only.is_none_or(|only| only.contains(&p.id));
        if let Some(p) = changeset.proposals.iter().filter(chosen).find(|p| p.conflict.is_some()) {
            let error = SessionError::Nothing("it no longer fits the project");
            return Err(SessionError::Conflict { label: p.label.clone(), error: Box::new(error) });
        }
        let ops = if only.is_none() {
            // Exactly what the author saw, new clip ids included.
            changeset.proposals.iter().flat_map(|p| p.ops.iter().cloned()).collect()
        } else {
            // Worked out again without the proposals left out.
            self.with_proposals(changeset.on, changeset.proposals.iter().filter(chosen))?.ops
        };
        let (title, on) = (changeset.title.clone(), changeset.on);
        self.changesets.retain(|c| c.id != id);
        self.commit_on(on, &title, ops)
    }

    /// Brings the changesets up to date with the project after it changed.
    fn rebase_changesets(&mut self) {
        for c in &mut self.changesets {
            c.rebase(&self.project, self.state);
        }
    }

    pub fn rename_changeset(&mut self, id: u64, title: &str) -> Result<(), SessionError> {
        let changeset = self.changesets.iter_mut().find(|c| c.id == id).ok_or(SessionError::UnknownChangeset(id))?;
        changeset.title = title.into();
        Ok(())
    }

    /// Drops changeset `id` without applying any of it.
    pub fn reject_changeset(&mut self, id: u64) -> Result<(), SessionError> {
        self.changeset(id)?;
        self.changesets.retain(|c| c.id != id);
        Ok(())
    }
}

/// Refuses `ops` when they would change what is on a locked track.
pub(super) fn respect_locks(project: &Project, ops: Vec<Op>) -> Result<Vec<Op>, SessionError> {
    let locked = |t: &Track| t.locked.then(|| t.name.clone());
    let on = |id: &TrackId| project.track(*id).and_then(locked);
    let holding = |id: &ClipId| project.clip(*id).and_then(|(t, _)| locked(t));
    let stopped = ops.iter().find_map(|op| match op {
        Op::AddClip { track, .. } => on(track),
        Op::SetClip { track, clip } => on(track).or_else(|| holding(&clip.id)),
        Op::RemoveClip { id } => holding(id),
        Op::RemoveTrack { id } => on(id),
        Op::SetSubtitles { track, .. } => on(track),
        _ => None,
    });
    match stopped {
        Some(track) => Err(SessionError::Locked(track)),
        None => Ok(ops),
    }
}

/// The ops for `edit` on `project`, and its undo label.
pub(super) fn edit_ops(project: &Project, edit: &Edit) -> Result<(&'static str, Vec<Op>), SessionError> {
    let (label, ops) = match edit {
        Edit::Split { at, clips } => ("Split", split(project, *at, clips)?),
        Edit::Delete { clips, ripple: false } => ("Delete", delete(project, clips)?),
        Edit::Delete { clips, ripple: true } => ("Ripple Delete", ripple_delete(project, clips)?),
        Edit::DetachSound { clips } => ("Detach Sound", detach_sound(project, clips)?),
        Edit::Trim { clip, edge, to } => ("Trim", trim(project, *clip, *edge, *to)?),
        Edit::Slip { clips, by } => ("Slip", slip(project, clips, *by)?),
        Edit::Roll { clip, to } => ("Move Cut", roll(project, *clip, *to)?),
        Edit::Nudge { clips, frames, slip: false } => ("Nudge", move_clips(project, clips, f64::from(*frames) / project.settings.rate.fps(), None)?),
        Edit::Nudge { clips, frames, slip: true } => ("Slip", slip(project, clips, f64::from(*frames) / project.settings.rate.fps())?),
        Edit::AddMarker { at, media, label } => ("Add Marker", add_marker(project, *at, *media, label.as_deref())?),
        Edit::SetMarker { marker, label, to } => (if to.is_some() { "Move Marker" } else { "Rename Marker" }, set_marker(project, *marker, label.as_deref(), *to)?),
        Edit::RemoveMarker { marker } => ("Delete Marker", vec![Op::RemoveMarker { id: find_marker(project, *marker)?.id }]),
        Edit::Move { clips, by, track } => ("Move", move_clips(project, clips, *by, *track)?),
        Edit::Restore { media, from, to, at } => ("Restore Cut", restore(project, *media, *from, *to, *at)?),
        Edit::SetLevel { clips, gain, fade_in, fade_out, at } => ("Volume", set_level(project, clips, *gain, *fade_in, *fade_out, *at)?),
        Edit::Place { clips, change, reset, at } => ("Change Picture", place(project, clips, change, *reset, *at)?),
        Edit::Grade { clips, change, reset, at } => ("Change Colour", grade(project, clips, change, *reset, *at)?),
        Edit::CutOut { clips, on, outline, color } => (if *on { "Cut Out" } else { "Undo Cut-out" }, cut_out(project, clips, *on, *outline, *color)?),
        Edit::SetZooms { clips, zooms } => ("Zoom", set_zooms(project, clips, zooms)?),
        Edit::SetCursor { clips, change } => ("Cursor", set_cursor(project, clips, change)?),
        Edit::Mount { clips, on, change } => (if *on { "Background" } else { "Remove Background" }, mount(project, clips, *on, change)?),
        Edit::InFront { clip } => ("Put in Front", thumbnail::in_front(project, *clip)?),
        Edit::Key { clips, props, at, on } => key(project, clips, props, *at, *on)?,
        Edit::Unkey { clips, props, at } => ("Remove Keyframes", with_keys(project, clips, props, *at, |c, props, at, near| c.unkeyed(props, at, near, true))?),
        Edit::MoveKeys { clip, from, to } => ("Move Keyframe", move_keys(project, *clip, *from, *to)?),
        Edit::Ease { clips, at, ease } => ("Keyframe Easing", with_keys(project, clips, &[], *at, |c, _, at, near| Clip { keys: c.keys.eased(at, *ease, near), ..c.clone() })?),
        Edit::Animate { clips, changes } => ("Animate", animate(project, clips, changes)?),
        Edit::Overlay { media, at, from, length } => ("Add on Top", overlay(project, *media, *at, *from, *length)?),
        Edit::PlaceMedia { media, at, track, insert } => ("Add Clip", place_media(project, *media, *at, *track, *insert)?),
        Edit::RemoveMedia { media } => ("Remove Media", remove_media(project, media)?),
        Edit::AddTitle { at, length, style, title, change } => ("Add Title", add_title(project, *at, *length, *style, title, change)?),
        Edit::SetTitle { clips, change } => (TITLE_LABEL, set_title(project, clips, change)?),
        Edit::AddCard { at, length, template, card, cue } => ("Add Card", add_card(project, *at, *length, *template, card, cue.as_ref())?),
        Edit::SetCard { clips, change } => (CARD_LABEL, set_card(project, clips, change)?),
        Edit::AddScene { at, length, scene, cue } => ("Add Scene", add_scene(project, *at, *length, scene, cue.as_ref())?),
        Edit::SetScene { clip, change } => (SCENE_LABEL, set_scene(project, *clip, change)?),
        Edit::SetLook { clips, change, shared } => ("Change Look", set_look(project, clips, change, *shared)?),
        Edit::SetTransition { clips, edge, transition } => {
            (if transition.is_some() { "Transition" } else { "Remove Transition" }, set_transition(project, clips, *edge, *transition)?)
        }
        Edit::SetSpeed { clips, speed, reverse, ripple } => ("Speed", set_speed(project, clips, *speed, *reverse, *ripple)?),
        Edit::Freeze { at, length, clip } => ("Freeze Frame", freeze(project, *at, *length, *clip)?),
        Edit::Paste { clips, at, insert } => (if *insert { "Insert" } else { "Paste" }, paste(project, clips, *at, *insert)?),
        Edit::SetFormat { width, height, rate } => ("Project Settings", set_format(project, *width, *height, *rate)?),
        Edit::Subtitles { add, remove, ends, skip, fresh } => {
            (if project.subtitles().is_some_and(|(t, _)| !t.clips.is_empty()) && !fresh { "Update Subtitles" } else { "Make Subtitles" }, set_subtitles(project, add, remove, ends, skip, *fresh)?)
        }
        Edit::SplitSubtitle { clip, words, at } => ("Split Subtitle", split_subtitle(project, *clip, *words, *at)?),
        Edit::WordSubtitles { lines } => ("Change Subtitles", word_subtitles(project, lines)?),
        Edit::ColourWords { on, words } => (if *on { "Colour Words" } else { "Stop Colouring Words" }, colour_words(project, *on, words)?),
        Edit::JoinSubtitles { clips } => ("Join Subtitles", join_subtitles(project, clips)?),
        Edit::AddTrack { track } => {
            let index = if *track == TrackKind::Video { edit::top(project) } else { project.tracks.len() };
            ("Add Track", vec![edit::add_track(project, *track, next_track_name(project, *track), index)])
        }
        Edit::RemoveTrack { track } => ("Delete Track", remove_track(project, *track)?),
        Edit::AddShort { name } => ("New Short", add_short(project, name.as_deref())),
        Edit::MakeShort { ranges, name } => ("Make Short", make_short(project, ranges, name.as_deref())?),
        Edit::Frame { clips, framing } => ("Framing", frame(project, clips, *framing)?),
        Edit::Follow { faces } => ("Follow the Face", follow_faces(project, faces)?),
        Edit::MakeThumbnail { name, at, media, like } => ("New Thumbnail", thumbnail::make(project, name.as_deref(), thumbnail::Source { at: *at, media: *media, like: *like })?),
        Edit::PickFrame { clip, at } => ("Change Frame", thumbnail::pick_frame(project, *clip, *at)?),
        Edit::MoveTrack { track, index } => ("Reorder", thumbnail::move_track(project, *track, *index)?),
        Edit::RenameShort { short, name } => ("Rename Short", rename_short(project, *short, name)?),
        Edit::RemoveShort { short } => ("Delete Short", remove_short(project, *short)?),
        Edit::SetTrack { track, name, muted, hidden, locked, duck } => {
            let t = project.track(*track).ok_or(EditError::UnknownTrack(*track))?;
            let name = name.as_deref().map(str::trim).filter(|n| !n.is_empty()).unwrap_or(&t.name).to_string();
            let (muted, hidden, locked) = (muted.unwrap_or(t.muted), hidden.unwrap_or(t.hidden), locked.unwrap_or(t.locked));
            if duck.is_some_and(|d| !d.is_finite()) {
                return Err(SessionError::Nothing("how much to lower a track by must be a number"));
            }
            let duck = duck.map_or(t.duck, |d| d.clamp(0.0, Track::MOST_DUCK));
            let same = (&name, muted, hidden, locked, duck) == (&t.name, t.muted, t.hidden, t.locked, t.duck);
            let op = Op::SetTrack { id: t.id, name, muted, hidden, locked, duck };
            ("Change Track", if same { Vec::new() } else { vec![op] })
        }
    };
    Ok((label, respect_locks(project, thumbnail::settle(project, edit, settle_subtitles(project, edit, ops))?)?))
}

/// The size a new short has.
const SHORT_SIZE: (u32, u32) = (1080, 1920);

fn add_short(project: &Project, name: Option<&str>) -> Vec<Op> {
    let tracks = blank_project().tracks.into_iter().map(|t| Track { id: TrackId(project.new_id()), ..t }).collect();
    new_short(project, name, tracks)
}

fn short_settings(project: &Project) -> Settings {
    // Chosen, so the first video put on it doesn't make it wide.
    Settings { width: SHORT_SIZE.0, height: SHORT_SIZE.1, chosen: true, ..project.full_settings().clone() }
}

/// Adds a short with these tracks, and opens it.
fn new_short(project: &Project, name: Option<&str>, tracks: Vec<Track>) -> Vec<Op> {
    let taken = |name: &str| project.shorts.iter().any(|s| s.name == name);
    let name = name.map(str::trim).filter(|n| !n.is_empty()).map_or_else(
        || (1..).map(|n| format!("Short {n}")).find(|n| !taken(n)).expect("there are more numbers than shorts"),
        str::to_string,
    );
    let id = ShortId(project.new_id());
    let settings = short_settings(project);
    vec![Op::AddShort { index: project.shorts.len(), short: Short { id, name, thumbnail: false, settings, tracks } }, Op::Open { short: Some(id) }]
}

pub(super) fn make_short(project: &Project, ranges: &[(f64, f64)], name: Option<&str>) -> Result<Vec<Op>, SessionError> {
    if project.on.is_some() {
        return Err(SessionError::Nothing("a short is made from the full video: open that first"));
    }
    if ranges.iter().any(|(from, to)| !from.is_finite() || !to.is_finite()) {
        return Err(SessionError::Nothing("times must be seconds on a timeline"));
    }
    let rate = project.settings.rate;
    let end = project.duration();
    let ranges: Vec<(Time, Time)> = ranges.iter().map(|&(from, to)| (snap(from, rate), snap(to, rate).min(end))).filter(|(from, to)| from < to).collect();
    let tracks = framing::copied(project, &ranges, &short_settings(project));
    if tracks.iter().all(|t| t.clips.is_empty()) {
        return Err(SessionError::Nothing("there is nothing to make a short from there"));
    }
    Ok(new_short(project, name, tracks))
}

fn frame(project: &Project, clips: &[ClipId], framing: Framing) -> Result<Vec<Op>, SessionError> {
    if !framing.is_finite() {
        return Err(SessionError::Nothing("the part of the picture to show must be numbers"));
    }
    let mut ids = clips.to_vec();
    ids.sort();
    ids.dedup();
    let seen: Vec<_> = ids.iter().filter_map(|&id| project.clip(id)).filter(|(t, c)| t.kind == TrackKind::Video && !c.is_drawn()).collect();
    if seen.is_empty() {
        return Err(SessionError::Nothing("no selected clip is footage to frame"));
    }
    let framed = seen.into_iter().map(|(t, c)| (t.id, c, framing.of(project, c, &project.settings)));
    Ok(framed.filter(|(_, c, new)| *c != new).map(|(track, _, clip)| Op::SetClip { track, clip }).collect())
}

fn follow_faces(project: &Project, faces: &[FacePath]) -> Result<Vec<Op>, SessionError> {
    let mut ops: Vec<Op> = Vec::new();
    for path in faces {
        let (track, c) = project.clip(path.clip).ok_or(EditError::UnknownClip(path.clip))?;
        if track.kind != TrackKind::Video || c.is_drawn() {
            return Err(SessionError::Nothing("only footage has a face to follow"));
        }
        let new = follow::followed(project, c, path).map_err(SessionError::Nothing)?;
        if new != *c {
            ops.push(Op::SetClip { track: track.id, clip: new });
        }
    }
    if faces.is_empty() {
        return Err(SessionError::Nothing("there is no face to follow"));
    }
    Ok(ops)
}

fn rename_short(project: &Project, short: ShortId, name: &str) -> Result<Vec<Op>, SessionError> {
    let old = project.short(short).ok_or(EditError::UnknownShort(short))?;
    let name = name.trim();
    if name.is_empty() {
        return Err(SessionError::Nothing("a short needs a name"));
    }
    Ok(if old.name == name { Vec::new() } else { vec![Op::RenameShort { id: short, name: name.into() }] })
}

fn remove_short(project: &Project, short: ShortId) -> Result<Vec<Op>, SessionError> {
    project.short(short).ok_or(EditError::UnknownShort(short))?;
    let close = (project.on == Some(short)).then_some(Op::Open { short: None });
    Ok(close.into_iter().chain([Op::RemoveShort { id: short }]).collect())
}

fn set_format(project: &Project, width: u32, height: u32, rate: Rate) -> Result<Vec<Op>, SessionError> {
    if [width, height].iter().any(|v| !(16..=8192).contains(v) || v % 2 != 0) {
        return Err(SessionError::Nothing("the width and height must be even numbers from 16 to 8192"));
    }
    // Rates are at most thousands over 1001, such as 60000/1001.
    if !rate.is_exact() || rate.num > 240_000 || rate.den > 1001 || !(1.0..=240.0).contains(&rate.fps()) {
        return Err(SessionError::Nothing("that frame rate isn't supported"));
    }
    let settings = Settings { width, height, rate, chosen: true, ..project.settings.clone() };
    Ok(if settings == project.settings { Vec::new() } else { vec![Op::SetSettings { settings }] })
}

fn set_level(project: &Project, clips: &[ClipId], gain: Option<f64>, fade_in: Option<f64>, fade_out: Option<f64>, at: Option<f64>) -> Result<Vec<Op>, SessionError> {
    if [gain, fade_in, fade_out, at].iter().flatten().any(|v| !v.is_finite()) {
        return Err(SessionError::Nothing("volume and fades must be numbers"));
    }
    let mut ops: Vec<Op> = Vec::new();
    let mut heard = false;
    let mut ids = clips.to_vec();
    ids.sort();
    ids.dedup();
    for id in ids {
        let Some((track, c)) = project.clip(id) else { continue };
        if !c.sound || !project.has_sound(c) {
            continue;
        }
        let fade = |secs: Option<f64>, now: Time| secs.map_or(now, |s| Time::from_secs_f64(s.max(0.0)).min(c.duration));
        let values: Vec<_> = gain.map(|g| (Prop::Gain, Prop::Gain.fit(g))).into_iter().collect();
        let new = c.with_values(&values, at.map(|t| into(project, c, t)), near(project));
        let level = Level {
            gain: new.level.gain,
            fade_in: fade(fade_in, c.level.fade_in),
            fade_out: fade(fade_out, c.level.fade_out),
        };
        heard = true;
        let new = Clip { level, ..new };
        if new != *c {
            ops.push(Op::SetClip { track: track.id, clip: new });
        }
    }
    if !heard {
        return Err(SessionError::Nothing("no selected clip has sound"));
    }
    Ok(ops)
}

fn place(project: &Project, clips: &[ClipId], change: &PlacementChange, reset: bool, at: Option<f64>) -> Result<Vec<Op>, SessionError> {
    finite(at)?;
    let mut ids = clips.to_vec();
    ids.sort();
    ids.dedup();
    let seen: Vec<(TrackId, &Clip)> =
        ids.iter().filter_map(|&id| project.clip(id)).filter(|(t, _)| t.kind == TrackKind::Video).map(|(t, c)| (t.id, c)).collect();
    if seen.is_empty() {
        return Err(SessionError::Nothing("no selected clip has a picture"));
    }
    let mut ops = Vec::new();
    let values = change.values();
    if values.iter().any(|(_, v)| !v.is_finite()) {
        return Err(SessionError::Nothing("the picture's position and size must be numbers"));
    }
    // Subtitles are all in the same place.
    let (lines, seen): (Vec<_>, Vec<_>) = seen.into_iter().partition(|(t, _)| project.track(*t).is_some_and(|t| t.subtitles.is_some()));
    if let Some((track, look)) = lines.first().and_then(|(id, _)| project.track(*id)).and_then(|t| Some((t, t.subtitles.as_ref()?))) {
        let base = if reset { Subtitles::new(&project.settings).placement } else { look.placement };
        let placement = change.of(base).clamped();
        if placement != look.placement || track.clips.iter().any(|c| c.placement != placement) {
            ops.push(Op::SetSubtitles { track: track.id, subtitles: Some(Subtitles { placement, ..look.clone() }) });
            ops.extend(track.clips.iter().map(|c| Op::SetClip { track: track.id, clip: Clip { placement, ..c.clone() } }));
        }
    }
    for (track, c) in seen {
        let base = if reset { Clip { placement: Placement::default(), keys: c.keys.only(|p| !Prop::PICTURE.contains(&p)), ..c.clone() } } else { c.clone() };
        let new = base.with_values(&values, at.map(|t| into(project, c, t)), near(project));
        let new = Clip { placement: new.placement.clamped(), ..new };
        if new != *c {
            ops.push(Op::SetClip { track, clip: new });
        }
    }
    Ok(ops)
}

fn grade(project: &Project, clips: &[ClipId], change: &GradeChange, reset: bool, at: Option<f64>) -> Result<Vec<Op>, SessionError> {
    finite(at)?;
    let mut ids = clips.to_vec();
    ids.sort();
    ids.dedup();
    // Titles and cards have colours of their own.
    let seen: Vec<(TrackId, &Clip)> =
        ids.iter().filter_map(|&id| project.clip(id)).filter(|(t, c)| t.kind == TrackKind::Video && !c.is_drawn()).map(|(t, c)| (t.id, c)).collect();
    if seen.is_empty() {
        return Err(SessionError::Nothing("no selected clip has a picture to colour"));
    }
    let mut ops = Vec::new();
    for (track, c) in seen {
        let base = if reset { Clip { grade: Grade::default(), keys: c.keys.only(|p| !Prop::COLOUR.contains(&p)), ..c.clone() } } else { c.clone() };
        let lut = change.lut.clone().unwrap_or_else(|| base.grade.lut.clone());
        let new = base.with_values(&change.values(), at.map(|t| into(project, c, t)), near(project));
        let grade = Grade { lut, ..new.grade.clone() };
        if !grade.is_finite() || change.values().iter().any(|(_, v)| !v.is_finite()) {
            return Err(SessionError::Nothing("changes to colour must be numbers"));
        }
        let new = Clip { grade: grade.clamped(), ..new };
        if new != *c {
            ops.push(Op::SetClip { track, clip: new });
        }
    }
    Ok(ops)
}

fn cut_out(project: &Project, clips: &[ClipId], on: bool, outline: Option<f64>, color: Option<Color>) -> Result<Vec<Op>, SessionError> {
    if outline.is_some_and(|v| !v.is_finite()) {
        return Err(SessionError::Nothing("the outline's width must be a number"));
    }
    let mut ids = clips.to_vec();
    ids.sort();
    ids.dedup();
    let held: Vec<_> = ids.iter().filter_map(|&id| project.clip(id)).filter(|(t, c)| t.kind == TrackKind::Video && project.can_cut_out(c)).collect();
    if held.is_empty() {
        return Err(SessionError::Nothing("only an image or a held frame can be cut out"));
    }
    let changed = held.into_iter().filter_map(|(track, c)| {
        let was = c.cut_out.unwrap_or_default();
        let cut_out = on.then(|| CutOut { outline: outline.unwrap_or(was.outline).clamp(0.0, CutOut::WIDEST), color: color.unwrap_or(was.color) });
        (cut_out != c.cut_out).then(|| Op::SetClip { track: track.id, clip: Clip { cut_out, ..c.clone() } })
    });
    Ok(changed.collect())
}

/// The clips whose picture can be zoomed in on and set on a background.
fn mountable<'a>(project: &'a Project, clips: &[ClipId]) -> Result<Vec<(TrackId, &'a Clip)>, SessionError> {
    let mut ids = clips.to_vec();
    ids.sort();
    ids.dedup();
    let seen: Vec<_> = ids.iter().filter_map(|&id| project.clip(id)).filter(|(t, c)| t.kind == TrackKind::Video && project.can_mount(c)).map(|(t, c)| (t.id, c)).collect();
    if seen.is_empty() { Err(SessionError::Nothing("no selected clip is footage or an image")) } else { Ok(seen) }
}

fn set_zooms(project: &Project, clips: &[ClipId], zooms: &[Zoom]) -> Result<Vec<Op>, SessionError> {
    if zooms.iter().any(|z| !z.is_finite()) {
        return Err(SessionError::Nothing("a zoom must be made of numbers"));
    }
    let zooms = zoom::settled(zooms);
    let changed = mountable(project, clips)?.into_iter().filter(|(_, c)| c.zooms != zooms);
    Ok(changed.map(|(track, c)| Op::SetClip { track, clip: Clip { zooms: zooms.clone(), ..c.clone() } }).collect())
}

fn set_cursor(project: &Project, clips: &[ClipId], change: &CursorChange) -> Result<Vec<Op>, SessionError> {
    let new: Vec<_> = mountable(project, clips)?.into_iter().map(|(track, c)| (track, c, change.of(c.cursor))).collect();
    if new.iter().any(|(.., cursor)| !cursor.is_finite()) {
        return Err(SessionError::Nothing("changes to the cursor must be numbers"));
    }
    let changed = new.into_iter().map(|(track, c, cursor)| (track, c, cursor.clamped())).filter(|(_, c, cursor)| c.cursor != *cursor);
    Ok(changed.map(|(track, c, cursor)| Op::SetClip { track, clip: Clip { cursor, ..c.clone() } }).collect())
}

fn mount(project: &Project, clips: &[ClipId], on: bool, change: &MountChange) -> Result<Vec<Op>, SessionError> {
    if let Some(Ground::Picture { media }) = change.ground
        && !project.media.get(&media).ok_or(EditError::UnknownMedia(media))?.still
    {
        return Err(SessionError::Nothing("only a still image can be a background"));
    }
    let new = mountable(project, clips)?.into_iter().map(|(track, c)| (track, c, on.then(|| change.of(c.mount.unwrap_or_default()))));
    let new: Vec<_> = new.collect();
    if new.iter().any(|(_, _, m)| m.is_some_and(|m| !m.is_finite())) {
        return Err(SessionError::Nothing("changes to a background must be numbers"));
    }
    // All of them, even those it leaves alone: see `type_into`.
    let ops = new.iter().map(|&(track, c, m)| Op::SetClip { track, clip: Clip { mount: m.map(Mount::clamped), ..c.clone() } });
    Ok(if new.iter().all(|(_, c, m)| m.map(Mount::clamped) == c.mount) { Vec::new() } else { ops.collect() })
}

fn finite(at: Option<f64>) -> Result<(), SessionError> {
    if at.is_some_and(|t| !t.is_finite()) { Err(SessionError::Nothing("times must be seconds on a timeline")) } else { Ok(()) }
}

/// A keyframe nearer than this counts as being at a time: up to half a frame
/// away, as a change of speed can leave one half way between two.
fn near(project: &Project) -> Time {
    Time(project.settings.rate.frame().0 / 2 + 1)
}

/// How far into `c` timeline second `at` is, or the nearest frame of it.
fn into(project: &Project, c: &Clip, at: f64) -> Time {
    let rate = project.settings.rate;
    (snap(at.min(1e6), rate) - c.start).min(c.duration - rate.frame()).max(Time::ZERO)
}

/// The clips as `change` has them, given which of `props` each one has, how
/// far into it `at` is, and how near that a keyframe is there.
fn with_keys(project: &Project, clips: &[ClipId], props: &[Prop], at: f64, change: impl Fn(&Clip, &[Prop], Time, Time) -> Clip) -> Result<Vec<Op>, SessionError> {
    finite(Some(at))?;
    let mut ids = clips.to_vec();
    ids.sort();
    ids.dedup();
    let mut ops = Vec::new();
    for (track, c) in ids.iter().filter_map(|&id| project.clip(id)) {
        let new = change(c, &suited(project, track, c, props), into(project, c, at), near(project));
        if new != *c {
            ops.push(Op::SetClip { track: track.id, clip: new });
        }
    }
    Ok(ops)
}

fn suited(project: &Project, track: &Track, c: &Clip, props: &[Prop]) -> Vec<Prop> {
    // Subtitles all look the same, all the time.
    if track.subtitles.is_some() {
        return Vec::new();
    }
    props.iter().copied().filter(|&p| p.suits(track.kind, c) && (p != Prop::Gain || project.has_sound(c))).collect()
}

fn key(project: &Project, clips: &[ClipId], props: &[Prop], at: f64, on: Option<bool>) -> Result<(&'static str, Vec<Op>), SessionError> {
    let add = |on: bool| {
        with_keys(project, clips, props, at, |c, props, at, near| {
            if !on {
                return c.unkeyed(props, at, near, false);
            }
            // Those with one there keep it as it is.
            let new: Vec<Prop> = props.iter().copied().filter(|&p| !c.keys.of(p).iter().any(|k| (k.at - at).0.abs() < near.0)).collect();
            c.keyed(&new, at, near)
        })
    };
    let ops = if on == Some(false) { Vec::new() } else { add(true)? };
    if !ops.is_empty() {
        return Ok(("Add Keyframe", ops));
    }
    let ops = if on == Some(true) { Vec::new() } else { add(false)? };
    if ops.is_empty() {
        return Err(SessionError::Nothing("there is nothing to add or remove a keyframe for there"));
    }
    Ok(("Remove Keyframe", ops))
}

fn move_keys(project: &Project, clip: ClipId, from: f64, to: f64) -> Result<Vec<Op>, SessionError> {
    finite(Some(to))?;
    let landing = project.clip(clip).map(|(_, c)| into(project, c, to)).ok_or(EditError::UnknownClip(clip))?;
    with_keys(project, &[clip], &[], from, |c, _, at, near| Clip { keys: c.keys.moved(at, landing, near), ..c.clone() })
}

fn animate(project: &Project, clips: &[ClipId], changes: &[Animation]) -> Result<Vec<Op>, SessionError> {
    if changes.iter().flat_map(|a| &a.keys).any(|k| !k.value.is_finite() || !k.at.is_finite() || !(0.0..=1e6).contains(&k.at)) {
        return Err(SessionError::Nothing("a keyframe needs a value, and a time in seconds from the clip's start"));
    }
    let props: Vec<Prop> = changes.iter().map(|a| a.prop).collect();
    let mut suits = false;
    let mut ids = clips.to_vec();
    ids.sort();
    ids.dedup();
    let mut ops = Vec::new();
    for (track, c) in ids.iter().filter_map(|&id| project.clip(id)) {
        let suited = suited(project, track, c, &props);
        suits |= !suited.is_empty();
        if changes.iter().flat_map(|a| &a.keys).any(|k| Time::from_secs_f64(k.at) > c.duration) {
            return Err(SessionError::Nothing("a keyframe is past the clip's end; its time is in seconds from the clip's start"));
        }
        let mut keys = c.keys.clone();
        for Animation { prop, keys: new } in changes.iter().filter(|a| suited.contains(&a.prop)) {
            let mut all: Vec<Key> = new.iter().map(|k| Key { at: snap(k.at, project.settings.rate), value: prop.fit(k.value), ease: k.ease }).collect();
            all.sort_by_key(|k| k.at);
            if all.windows(2).any(|w| w[0].at == w[1].at) {
                return Err(SessionError::Nothing("two keyframes for the same thing can't be on one frame"));
            }
            keys.replace(*prop, all);
        }
        if keys != c.keys {
            ops.push(Op::SetClip { track: track.id, clip: Clip { keys, ..c.clone() } });
        }
    }
    if !suits {
        return Err(SessionError::Nothing("none of those clips has that to animate"));
    }
    Ok(ops)
}

fn overlay(project: &Project, media: MediaId, at: f64, from: Option<f64>, length: Option<f64>) -> Result<Vec<Op>, SessionError> {
    let m = project.media.get(&media).ok_or(EditError::UnknownMedia(media))?;
    if !m.has_video {
        return Err(SessionError::Nothing("that file has no picture to lay on top"));
    }
    // Far enough for any timeline, and nowhere near overflowing.
    if [Some(at), from, length].into_iter().flatten().any(|v| !v.is_finite() || v > 1e6) {
        return Err(SessionError::Nothing("times must be seconds on a timeline"));
    }
    let rate = project.settings.rate;
    let start = snap(at, rate);
    let source_in = if m.still { Time::ZERO } else { snap(from.unwrap_or(0.0), rate) };
    let wanted = length.map_or(m.duration, |l| snap(l, rate));
    let duration = if m.still { wanted } else { wanted.min(m.duration - source_in) };
    if duration <= Time::ZERO {
        return Err(SessionError::Nothing("none of the file is left from there"));
    }
    let clip = Clip {
        id: ClipId(project.new_id()),
        media,
        start,
        source_in,
        duration,
        sound: true,
        level: Default::default(),
        placement: Default::default(),
        grade: Default::default(),
        cut_out: None,
        zooms: Vec::new(),
        mount: None,
        cursor: Default::default(),
        title: None,
        card: None,
        scene: None,
        enter: None,
        exit: None,
        speed: Default::default(),
        keys: Default::default(),
        spoken: None,
        cue: None,
    };
    lay_on_top(project, clip)
}

fn place_media(project: &Project, media: MediaId, at: Option<f64>, track: Option<TrackId>, insert: bool) -> Result<Vec<Op>, SessionError> {
    let m = project.media.get(&media).ok_or(EditError::UnknownMedia(media))?;
    if at.is_some_and(|t| !t.is_finite() || t > 1e6) {
        return Err(SessionError::Nothing("times must be seconds on a timeline"));
    }
    if project.on_thumbnail() {
        return overlay(project, media, thumbnail::MOMENT, None, None);
    }
    let kind = match track {
        Some(id) => project.track(id).ok_or(EditError::UnknownTrack(id))?.kind,
        None if m.has_video => TrackKind::Video,
        None => TrackKind::Audio,
    };
    if kind == TrackKind::Video && !m.has_video {
        return Err(SessionError::Nothing("a file with only sound goes on an audio track"));
    }
    if kind == TrackKind::Audio && !m.has_audio {
        return Err(SessionError::Nothing("that file has no sound for an audio track"));
    }
    let Some(at) = at else {
        let mut draft = Draft::new(project);
        let track = track.map_or_else(|| draft.first_track(kind), Ok)?;
        let clip = edit::append(&draft.project, track, media)?;
        draft.apply([clip])?;
        return Ok(draft.ops);
    };
    if track.is_none() && !insert && kind == TrackKind::Video {
        return overlay(project, media, at, None, None);
    }
    let start = snap(at, project.settings.rate);
    let end = start + m.duration;
    let mut draft = Draft::new(project);
    if insert {
        let ops = edit::make_room(&draft.project, start, m.duration);
        draft.apply(ops)?;
    }
    let track = match track {
        Some(track) => track,
        None if insert => draft.first_track(kind)?,
        None => {
            let free = |t: &&Track| t.kind == kind && !t.locked && t.clips.iter().all(|c| c.end() <= start || c.start >= end);
            match project.tracks.iter().find(free) {
                Some(t) => t.id,
                None => draft.add_track(kind, next_track_name(project, kind), project.tracks.len())?,
            }
        }
    };
    let Op::AddClip { clip, .. } = edit::append(&draft.project, track, media)? else { unreachable!("append builds AddClip") };
    let ops = edit::overwrite(&draft.project, track, Clip { start, ..clip })?;
    draft.apply(ops)?;
    Ok(draft.ops)
}

fn remove_media(project: &Project, media: &[MediaId]) -> Result<Vec<Op>, SessionError> {
    if project.all_tracks().flat_map(|t| &t.clips).any(|c| media.iter().any(|&m| c.uses(m))) {
        return Err(SessionError::Nothing("clips still use that file; delete them first"));
    }
    let markers = project.markers.iter().filter(|m| media.contains(&m.media)).map(|m| Op::RemoveMarker { id: m.id });
    let files = project.media.keys().filter(|id| media.contains(id)).map(|&id| Op::RemoveMedia { id });
    Ok(markers.chain(files).collect())
}

/// Adds `clip` on the lowest video track above everything there then with
/// room for it, or on a new one.
fn lay_on_top(project: &Project, clip: Clip) -> Result<Vec<Op>, SessionError> {
    // The tracks above the highest with something on it then.
    let busy = |t: &Track| t.clips.iter().any(|c| c.end() > clip.start && c.start < clip.end());
    let above: Vec<&Track> = project.tracks.iter().filter(|t| t.kind == TrackKind::Video && t.subtitles.is_none()).take_while(|t| !busy(t)).collect();
    // On a hidden track it wouldn't be seen.
    if let Some(t) = above.into_iter().rev().find(|t| !t.locked && !t.hidden) {
        return Ok(vec![Op::AddClip { track: t.id, clip }]);
    }
    let mut draft = Draft::new(project);
    let track = draft.add_track(TrackKind::Video, next_track_name(project, TrackKind::Video), edit::top(project))?;
    draft.apply([Op::AddClip { track, clip }])?;
    Ok(draft.ops)
}

fn add_title(project: &Project, at: f64, length: Option<f64>, style: TitleStyle, title: &TitleChange, change: &PlacementChange) -> Result<Vec<Op>, SessionError> {
    let blank = drawn_clip(project, at, length)?;
    let (made, placement) = style.title();
    let (title, placement) = (title.of(made), change.of(placement));
    if !title.is_finite() || !placement.is_finite() {
        return Err(SessionError::Nothing("a title's sizes and position must be numbers"));
    }
    lay_on_top(project, Clip { placement: placement.clamped(), title: Some(title.clamped()), ..blank })
}

fn add_card(project: &Project, at: f64, length: Option<f64>, template: Template, change: &CardChange, cue: Option<&CueKey>) -> Result<Vec<Op>, SessionError> {
    check_cue(project, cue)?;
    let blank = drawn_clip(project, at, length)?;
    lay_on_top(project, Clip { card: Some(change.of(Card::new(template)).clamped()), cue: cue.cloned(), ..blank })
}

fn check_cue(project: &Project, cue: Option<&CueKey>) -> Result<(), SessionError> {
    let Some(key) = cue else { return Ok(()) };
    let script = project.script(key.script).ok_or(EditError::UnknownScript(key.script))?;
    if !changeset::has_cue(&crate::script::parse(&script.source), key) {
        return Err(EditError::UnknownCue(key.text.clone()).into());
    }
    Ok(())
}

fn add_scene(project: &Project, at: f64, length: f64, scene: &Scene, cue: Option<&CueKey>) -> Result<Vec<Op>, SessionError> {
    check_cue(project, cue)?;
    let blank = drawn_clip(project, at, Some(length))?;
    lay_on_top(project, Clip { scene: Some(Box::new(scene.clone())), cue: cue.cloned(), ..blank })
}

/// Changes the scene `clip`, all of it when it was split.
fn set_scene(project: &Project, clip: ClipId, change: &SceneChange) -> Result<Vec<Op>, SessionError> {
    let found = project.clip(clip).and_then(|(track, c)| Some((track, c.scene.as_ref()?, track.card_run(c)?)));
    let Some((track, now, run)) = found else { return Err(SessionError::Nothing("that clip isn't a scene")) };
    let scene = change.of(now).map_err(EditError::BadScene)?;
    if scene == **now {
        return Ok(Vec::new());
    }
    Ok(track.clips[run].iter().map(|c| Op::SetClip { track: track.id, clip: Clip { scene: Some(Box::new(scene.clone())), ..c.clone() } }).collect())
}

/// A clip with no media behind it, for a title, a card or a scene to go in.
fn drawn_clip(project: &Project, at: f64, length: Option<f64>) -> Result<Clip, SessionError> {
    let length = length.unwrap_or(TITLE_SECS);
    if [at, length].iter().any(|v| !v.is_finite() || *v > 1e6) {
        return Err(SessionError::Nothing("times must be seconds on a timeline"));
    }
    let rate = project.settings.rate;
    Ok(Clip {
        id: ClipId(project.new_id()),
        media: MediaId::NONE,
        start: snap(at, rate),
        source_in: Time::ZERO,
        duration: snap(length, rate).max(rate.frame()),
        sound: false,
        level: Default::default(),
        placement: Default::default(),
        grade: Default::default(),
        cut_out: None,
        zooms: Vec::new(),
        mount: None,
        cursor: Default::default(),
        title: None,
        card: None,
        scene: None,
        enter: None,
        exit: None,
        speed: Default::default(),
        keys: Default::default(),
        spoken: None,
        cue: None,
    })
}

fn set_card(project: &Project, clips: &[ClipId], change: &CardChange) -> Result<Vec<Op>, SessionError> {
    let mut ids = clips.to_vec();
    ids.sort();
    ids.dedup();
    let mut ops = Vec::new();
    let mut changed = false;
    for (track, c) in ids.iter().filter_map(|&id| project.clip(id)) {
        let Some(now) = &c.card else { continue };
        let card = change.of(now.clone()).clamped();
        changed |= card != *now;
        ops.push(Op::SetClip { track: track.id, clip: Clip { card: Some(card), ..c.clone() } });
    }
    if ops.is_empty() {
        return Err(SessionError::Nothing("no selected clip is a card"));
    }
    // All of them, as for titles.
    Ok(if changed { ops } else { Vec::new() })
}

fn set_look(project: &Project, clips: &[ClipId], change: &CardLookChange, shared: bool) -> Result<Vec<Op>, SessionError> {
    if change.corner.is_some_and(|c| !c.is_finite()) {
        return Err(SessionError::Nothing("how round corners are must be a number"));
    }
    if clips.is_empty() {
        let look = change.of(&project.look).clamped();
        return Ok(if look == project.look { Vec::new() } else { vec![Op::SetLook { look }] });
    }
    let mut ids = clips.to_vec();
    ids.sort();
    ids.dedup();
    let mut ops = Vec::new();
    let mut changed = false;
    for (track, c) in ids.iter().filter_map(|&id| project.clip(id)) {
        let Some(card) = &c.card else { continue };
        let look = (!shared).then(|| Box::new(change.of(card.look.as_deref().unwrap_or(&project.look)).clamped()));
        changed |= look != card.look;
        ops.push(Op::SetClip { track: track.id, clip: Clip { card: Some(Card { look, ..card.clone() }), ..c.clone() } });
    }
    if ops.is_empty() {
        return Err(SessionError::Nothing("no selected clip is a card"));
    }
    // All of them, as for titles.
    Ok(if changed { ops } else { Vec::new() })
}

fn set_title(project: &Project, clips: &[ClipId], change: &TitleChange) -> Result<Vec<Op>, SessionError> {
    let mut ids = clips.to_vec();
    ids.sort();
    ids.dedup();
    let mut ops = Vec::new();
    let mut changed = false;
    // How subtitles look is for all of them.
    let look = TitleChange { text: None, detail: None, ..change.clone() };
    if look != TitleChange::default()
        && let Some((track, subtitles)) = project.subtitles().filter(|(t, _)| ids.iter().any(|&id| t.clips.iter().any(|c| c.id == id)))
    {
        let title = look.of(subtitles.title.clone());
        if !title.is_finite() {
            return Err(SessionError::Nothing("a title's sizes must be numbers"));
        }
        let title = title.clamped();
        changed |= title != subtitles.title;
        ops.push(Op::SetSubtitles { track: track.id, subtitles: Some(Subtitles { title, ..subtitles.clone() }) });
        for c in track.clips.iter().filter(|c| !ids.contains(&c.id)) {
            let Some(now) = &c.title else { continue };
            let title = look.of(now.clone()).clamped();
            changed |= title != *now;
            ops.push(Op::SetClip { track: track.id, clip: Clip { title: Some(title), ..c.clone() } });
        }
    }
    for (track, c) in ids.iter().filter_map(|&id| project.clip(id)) {
        let Some(now) = &c.title else { continue };
        let title = change.of(now.clone());
        if !title.is_finite() {
            return Err(SessionError::Nothing("a title's sizes must be numbers"));
        }
        let title = title.clamped();
        changed |= title != *now;
        let spoken = c.spoken.clone().map(|s| Spoken { fixed: s.fixed || title.text != now.text, ..s });
        ops.push(Op::SetClip { track: track.id, clip: Clip { title: Some(title), spoken, ..c.clone() } });
    }
    if ops.is_empty() {
        return Err(SessionError::Nothing("no selected clip is a title"));
    }
    // All of them, even those already like that: undoing this then restores
    // each one, whatever joins the same step.
    Ok(if changed { ops } else { Vec::new() })
}

fn set_transition(project: &Project, clips: &[ClipId], edge: edit::Edge, new: Option<NewTransition>) -> Result<Vec<Op>, SessionError> {
    let rate = project.settings.rate;
    let transition = match new {
        None => None,
        Some(new) => {
            let length = new.length.unwrap_or(TRANSITION_SECS);
            if !length.is_finite() {
                return Err(SessionError::Nothing("a transition's length must be a number"));
            }
            let length = snap(length.min(Transition::LONGEST.as_secs_f64()), rate).clamp(rate.frame(), Transition::LONGEST);
            // Always solid: it is what shows when neither picture does.
            let color = Color { a: 255, ..new.color.unwrap_or(Color::BLACK) };
            Some(Transition { kind: new.kind, length, direction: new.direction, color })
        }
    };
    // A clip can change at both ends, from the clips either side of it.
    let mut changed: BTreeMap<ClipId, (TrackId, Clip)> = BTreeMap::new();
    let mut found = false;
    for (ti, ci) in clips.iter().filter_map(|&id| project.find_clip(id)) {
        found = true;
        let track = &project.tracks[ti];
        // The clips that end and start there.
        let (before, after) = match edge {
            edit::Edge::Start => (ci.checked_sub(1).filter(|&p| track.clips[p].end() == track.clips[ci].start), Some(ci)),
            edit::Edge::End => (Some(ci), Some(ci + 1).filter(|&n| track.clips.get(n).is_some_and(|n| n.start == track.clips[ci].end()))),
        };
        let mut change = |i: usize, set: &dyn Fn(&mut Clip)| {
            let c = &track.clips[i];
            set(&mut changed.entry(c.id).or_insert_with(|| (track.id, c.clone())).1);
        };
        if let Some(before) = before {
            change(before, &|c| c.exit = transition.filter(|_| after.is_none()));
        }
        if let Some(after) = after {
            change(after, &|c| c.enter = transition);
        }
    }
    if !found {
        return Err(SessionError::Nothing("no clip selected"));
    }
    Ok(changed
        .into_iter()
        .filter(|(id, (_, clip))| project.clip(*id).is_some_and(|(_, was)| was != clip))
        .map(|(_, (track, clip))| Op::SetClip { track, clip })
        .collect())
}

fn set_speed(project: &Project, clips: &[ClipId], times: Option<f64>, reverse: Option<bool>, ripple: bool) -> Result<Vec<Op>, SessionError> {
    if times.is_some_and(|t| !t.is_finite() || t <= 0.0) {
        return Err(SessionError::Nothing("the speed must be a number above 0"));
    }
    let mut speeds: BTreeMap<ClipId, Speed> = BTreeMap::new();
    let mut found = false;
    for (track, c) in clips.iter().filter_map(|&id| project.clip(id)) {
        if project.is_still(c) || c.speed.frozen() {
            continue;
        }
        if track.locked {
            return Err(SessionError::Locked(track.name.clone()));
        }
        found = true;
        let speed = Speed::new(times.unwrap_or(c.speed.factor()), reverse.unwrap_or(c.speed.reversed()));
        if speed != c.speed {
            speeds.insert(c.id, speed);
        }
    }
    if !found {
        return Err(SessionError::Nothing("no selected clip has a speed to change"));
    }
    let short = SessionError::Nothing("a clip is too short to play that fast");
    if ripple {
        return edit::retime(project, &speeds).ok_or(short);
    }
    // Each on its own, up to where the next one starts.
    let mut ops = Vec::new();
    let mut alone = project.clone();
    for (id, speed) in speeds {
        let (track, c) = project.clip(id).ok_or(EditError::UnknownClip(id))?;
        alone.tracks = vec![Track { clips: vec![c.clone()], ..Track::new(track.id, track.kind, track.name.clone()) }];
        let Some(retimed) = edit::retime(&alone, &BTreeMap::from([(id, speed)])) else { return Err(short) };
        let next = track.clips.iter().map(|n| n.start).filter(|&s| s >= c.end()).min().unwrap_or(Time(i64::MAX));
        ops.extend(retimed.into_iter().map(|op| match op {
            Op::SetClip { track, clip } if clip.end() > next => Op::SetClip { track, clip: c.at_speed(speed, next - c.start) },
            op => op,
        }));
    }
    Ok(ops)
}

fn freeze(project: &Project, at: f64, length: Option<f64>, clip: Option<ClipId>) -> Result<Vec<Op>, SessionError> {
    let length = length.unwrap_or(FREEZE_SECS);
    if [at, length].iter().any(|v| !v.is_finite() || *v > 1e6) {
        return Err(SessionError::Nothing("times must be seconds on a timeline"));
    }
    let rate = project.settings.rate;
    let at = snap(at, rate);
    let moves = |c: &&Clip| !project.is_still(c) && !c.speed.frozen();
    let there = match clip {
        Some(id) => project.clip(id).filter(|(t, c)| t.kind == TrackKind::Video && c.start <= at && at < c.end()).map(|(_, c)| c),
        None => project.tracks.iter().filter(|t| t.kind == TrackKind::Video && !t.hidden).filter_map(|t| t.clip_at(at)).find(moves),
    };
    let clip = there.filter(moves).ok_or(SessionError::Nothing("no video is playing there to freeze"))?;
    Ok(edit::freeze(project, clip.id, at, snap(length, rate).max(rate.frame()))?)
}

fn paste(project: &Project, clips: &[Copied], at: f64, insert: bool) -> Result<Vec<Op>, SessionError> {
    let Some(first) = clips.iter().map(|c| c.clip.start).min() else { return Err(SessionError::Nothing("nothing copied to paste")) };
    let last = clips.iter().map(|c| c.clip.end()).max().unwrap_or(first);
    // Over nothing on a thumbnail, where all there is lasts as long.
    let at = snap(if project.on_thumbnail() { thumbnail::LENGTH } else { at }, project.settings.rate);
    let mut draft = Draft::new(project);
    if insert {
        let ops = edit::make_room(&draft.project, at, last - first);
        draft.apply(ops)?;
    }
    // Where each track's clips go: two tracks never land on one, where the
    // second would replace the first.
    let mut onto: HashMap<TrackId, TrackId> = HashMap::new();
    for c in clips {
        if draft.project.track(c.track).is_some_and(|t| t.kind == c.kind) {
            onto.insert(c.track, c.track);
        }
    }
    for copied in clips {
        let track = match onto.get(&copied.track) {
            Some(&t) => t,
            None => {
                let free = draft.project.tracks.iter().find(|t| t.kind == copied.kind && !t.locked && t.subtitles.is_none() && !onto.values().any(|&o| o == t.id));
                let t = match free {
                    Some(t) => t.id,
                    None => {
                        let index = if copied.kind == TrackKind::Video { edit::top(&draft.project) } else { draft.project.tracks.len() };
                        let name = next_track_name(&draft.project, copied.kind);
                        draft.add_track(copied.kind, name, index)?
                    }
                };
                onto.insert(copied.track, t);
                t
            }
        };
        let clip = Clip { id: ClipId(draft.project.new_id()), start: at + (copied.clip.start - first), ..copied.clip.clone() };
        let ops = edit::overwrite(&draft.project, track, clip)?;
        draft.apply(ops)?;
    }
    Ok(draft.ops)
}

/// What `edit` means for subtitles, beyond what it does to any title. Those
/// it moves or trims are where the user wants them. Those it takes off their
/// track are titles like any other, and those it deletes stay away.
fn settle_subtitles(project: &Project, edit: &Edit, mut ops: Vec<Op>) -> Vec<Op> {
    let placed: &[ClipId] = match edit {
        Edit::Trim { clip, .. } => std::slice::from_ref(clip),
        Edit::Move { clips, .. } | Edit::Nudge { clips, .. } => clips,
        _ => &[],
    };
    let rolled = matches!(edit, Edit::Roll { .. });
    let holds = |id: TrackId| project.track(id).is_none_or(|t| t.subtitles.is_some());
    for op in &mut ops {
        if let Op::AddClip { track, clip } | Op::SetClip { track, clip } = op
            && let Some(spoken) = &mut clip.spoken
        {
            spoken.timed |= rolled || placed.contains(&clip.id);
            if !holds(*track) {
                clip.spoken = None;
            }
        }
    }
    if let Edit::Delete { clips, ripple: false } = edit
        && let Some((track, subtitles)) = project.subtitles()
    {
        let gone: Vec<Stretch> = track.clips.iter().filter(|c| clips.contains(&c.id)).filter_map(|c| c.spoken.as_ref()).flat_map(|s| s.parts.clone()).collect();
        if !gone.is_empty() {
            let skipped = subtitles.skipped.iter().copied().chain(gone).collect();
            ops.push(Op::SetSubtitles { track: track.id, subtitles: Some(Subtitles { skipped, ..subtitles.clone() }) });
        }
    }
    ops
}

fn set_subtitles(project: &Project, add: &[NewLine], remove: &[ClipId], ends: &[(ClipId, f64)], skip: &[Stretch], fresh: bool) -> Result<Vec<Op>, SessionError> {
    if add.iter().any(|l| !l.start.is_finite() || !l.end.is_finite() || l.end > 1e6) || ends.iter().any(|(_, t)| !t.is_finite()) {
        return Err(SessionError::Nothing("times must be seconds on a timeline"));
    }
    let rate = project.settings.rate;
    let mut draft = Draft::new(project);
    let (track, look) = match project.subtitles() {
        Some((t, look)) => (t.id, look.clone()),
        None if add.is_empty() => return Err(SessionError::Nothing("there is nothing said to put in subtitles")),
        None => {
            let look = Subtitles::new(&project.settings);
            let mut op = edit::add_track(project, TrackKind::Video, "Subtitles", 0);
            let Op::AddTrack { track, .. } = &mut op else { unreachable!("add_track builds AddTrack") };
            track.subtitles = Some(look.clone());
            let id = track.id;
            draft.apply([op])?;
            (id, look)
        }
    };
    let there: Vec<Clip> = draft.project.track(track).map(|t| t.clips.clone()).unwrap_or_default();
    draft.apply(there.iter().filter(|c| fresh || remove.contains(&c.id)).map(|c| Op::RemoveClip { id: c.id }))?;
    let skipped: Vec<Stretch> = look.skipped.iter().filter(|_| !fresh).chain(skip).copied().collect();
    if skipped != look.skipped {
        draft.apply([Op::SetSubtitles { track, subtitles: Some(Subtitles { skipped, ..look.clone() }) }])?;
    }
    for &(id, end) in ends {
        let end = snap(end, rate);
        if let Some((t, c)) = draft.project.clip(id)
            && t.id == track
            && c.start < end
            && end < c.end()
        {
            let op = Op::SetClip { track, clip: c.with_end(end) };
            draft.apply([op])?;
        }
    }
    for line in add {
        let (mut start, mut end) = (snap(line.start, rate), snap(line.end, rate));
        let Some(t) = draft.project.track(track) else { continue };
        for c in &t.clips {
            // Whichever side of it leaves more.
            if c.end() > start && c.start < end {
                if c.start - start >= end - c.end() { end = c.start } else { start = c.end() }
            }
        }
        if end <= start || line.text.trim().is_empty() {
            continue;
        }
        let clip = Clip {
            id: ClipId(draft.project.new_id()),
            media: MediaId::NONE,
            start,
            source_in: Time::ZERO,
            duration: end - start,
            sound: false,
            level: Default::default(),
            placement: look.placement,
            grade: Default::default(),
            cut_out: None,
            zooms: Vec::new(),
            mount: None,
            cursor: Default::default(),
            title: Some(Title { text: line.text.clone(), ..look.title.clone() }.clamped()),
            card: None,
            scene: None,
            enter: None,
            exit: None,
            speed: Default::default(),
            keys: Default::default(),
            spoken: line.spoken.clone(),
            cue: None,
        };
        draft.apply([Op::AddClip { track, clip }])?;
    }
    if draft.ops.is_empty() {
        return Err(SessionError::Nothing("the subtitles are up to date"));
    }
    Ok(draft.ops)
}

/// A subtitle, with the track it is on.
fn subtitle(project: &Project, id: ClipId) -> Result<(&Track, &Clip, &Title), SessionError> {
    let (track, c) = project.clip(id).ok_or(EditError::UnknownClip(id))?;
    let title = c.title.as_ref().filter(|_| track.subtitles.is_some()).ok_or(SessionError::Nothing("that isn't a subtitle"))?;
    Ok((track, c, title))
}

fn split_subtitle(project: &Project, id: ClipId, words: usize, at: Option<f64>) -> Result<Vec<Op>, SessionError> {
    let (track, c, title) = subtitle(project, id)?;
    finite(at)?;
    let all: Vec<&str> = title.text.split_whitespace().collect();
    let frame = project.settings.rate.frame();
    if words == 0 || words >= all.len() || c.duration < frame + frame {
        return Err(SessionError::Nothing("there is nothing to split off that line"));
    }
    let row = subtitles::row(project);
    let (head, tail) = (all[..words].join(" "), all[words..].join(" "));
    let length = |s: &str| s.chars().count() as f64;
    let through = length(&head) / (length(&head) + length(&tail));
    let at = snap(at.unwrap_or(c.start.as_secs_f64() + c.duration.as_secs_f64() * through), project.settings.rate).clamp(c.start + frame, c.end() - frame);
    let (first, second) = match &c.spoken {
        Some(s) => {
            // What is heard then, to split what it is of at the same moment.
            let playing = project.tracks.iter().filter(|t| t.subtitles.is_none() && !t.muted).filter_map(|t| t.clip_at(at));
            let moment = playing.map(|p| (p.media, p.media_at(at))).find(|(m, t)| s.parts.iter().any(|p| p.media == *m && p.from <= *t && *t <= p.to));
            let (a, b) = s.split(moment, through);
            (Some(a), Some(b))
        }
        None => (None, None),
    };
    let said = |text: &str| Some(Title { text: subtitles::rows(text, row), ..title.clone() });
    let new = Clip { id: ClipId(project.new_id()), title: said(&tail), spoken: second, enter: None, ..c.with_start(at) };
    Ok(vec![
        Op::SetClip { track: track.id, clip: Clip { title: said(&head), spoken: first, exit: None, ..c.with_end(at) } },
        Op::AddClip { track: track.id, clip: new },
    ])
}

fn word_subtitles(project: &Project, lines: &[(ClipId, String)]) -> Result<Vec<Op>, SessionError> {
    let mut ops = Vec::new();
    for (id, text) in lines {
        let (track, c, title) = subtitle(project, *id)?;
        let title = Title { text: text.clone(), ..title.clone() }.clamped();
        if c.title.as_ref() != Some(&title) {
            let spoken = c.spoken.clone().map(|s| Spoken { fixed: true, ..s });
            ops.push(Op::SetClip { track: track.id, clip: Clip { title: Some(title), spoken, ..c.clone() } });
        }
    }
    if ops.is_empty() {
        return Err(SessionError::Nothing("those subtitles already say that"));
    }
    Ok(ops)
}

fn colour_words(project: &Project, on: bool, words: &[(ClipId, Vec<SaidWord>)]) -> Result<Vec<Op>, SessionError> {
    let (track, look) = project.subtitles().ok_or(SessionError::Nothing("there are no subtitles"))?;
    let mut ops = Vec::new();
    if look.colour_words != on {
        ops.push(Op::SetSubtitles { track: track.id, subtitles: Some(Subtitles { colour_words: on, ..look.clone() }) });
    }
    for (id, words) in words {
        let (track, c, _) = subtitle(project, *id)?;
        if let Some(spoken) = c.spoken.clone().filter(|s| s.words.is_empty() && !words.is_empty()) {
            ops.push(Op::SetClip { track: track.id, clip: Clip { spoken: Some(Spoken { words: words.clone(), ..spoken }), ..c.clone() } });
        }
    }
    if ops.is_empty() {
        return Err(SessionError::Nothing(if on { "the words are already coloured as they are said" } else { "the words aren't coloured" }));
    }
    Ok(ops)
}

fn join_subtitles(project: &Project, clips: &[ClipId]) -> Result<Vec<Op>, SessionError> {
    for &id in clips {
        subtitle(project, id)?;
    }
    let joined = project.subtitles().map(|(t, _)| (t, t.clips.iter().enumerate().filter(|(_, c)| clips.contains(&c.id)).collect::<Vec<_>>()));
    let Some((track, lines)) = joined.filter(|(_, l)| l.len() > 1) else {
        return Err(SessionError::Nothing("choose two or more subtitles to join"));
    };
    if lines.windows(2).any(|w| w[0].0 + 1 != w[1].0) {
        return Err(SessionError::Nothing("only subtitles that follow each other can be joined"));
    }
    let (first, last) = (lines[0].1, lines[lines.len() - 1].1);
    let texts: Vec<&str> = lines.iter().filter_map(|(_, c)| c.title.as_ref()).map(|t| t.text.as_str()).collect();
    let spoken: Vec<&Spoken> = lines.iter().filter_map(|(_, c)| c.spoken.as_ref()).collect();
    let spoken = (!spoken.is_empty()).then(|| Spoken {
        parts: spoken.iter().flat_map(|s| s.parts.clone()).collect(),
        // Words of the user's own among them count as corrections.
        fixed: spoken.iter().any(|s| s.fixed) || spoken.len() < lines.len(),
        timed: spoken.iter().any(|s| s.timed),
        words: spoken.iter().flat_map(|s| s.words.clone()).collect(),
    });
    let title = first.title.clone().map(|t| Title { text: subtitles::rows(&texts.join(" "), subtitles::row(project)), ..t }.clamped());
    let mut ops: Vec<Op> = lines[1..].iter().map(|(_, c)| Op::RemoveClip { id: c.id }).collect();
    ops.push(Op::SetClip { track: track.id, clip: Clip { title, spoken, exit: last.exit, ..first.with_end(last.end()) } });
    Ok(ops)
}

fn remove_track(project: &Project, track: TrackId) -> Result<Vec<Op>, SessionError> {
    let t = project.track(track).ok_or(EditError::UnknownTrack(track))?;
    if t.subtitles.is_none() && project.tracks.iter().filter(|o| o.kind == t.kind && o.subtitles.is_none()).count() < 2 {
        return Err(SessionError::Nothing("that's the only track of its kind"));
    }
    Ok(vec![Op::RemoveTrack { id: track }])
}

fn split(project: &Project, at: f64, clips: &[ClipId]) -> Result<Vec<Op>, SessionError> {
    let at = snap(at, project.settings.rate);
    let inside = |c: &Clip| c.start < at && at < c.end();
    let mut targets: Vec<ClipId> = if clips.is_empty() {
        project.tracks.iter().filter(|t| !t.locked && t.subtitles.is_none()).flat_map(|t| t.clips.iter().filter(|c| inside(c)).map(|c| c.id)).collect()
    } else {
        clips.iter().copied().filter(|&id| project.clip(id).is_some_and(|(_, c)| inside(c))).collect()
    };
    targets.sort();
    targets.dedup();
    if targets.is_empty() {
        return Err(SessionError::Nothing("no clip to split at the playhead"));
    }
    let mut draft = Draft::new(project);
    for id in targets {
        let ops = match draft.project.clip(id) {
            Some((t, c)) if t.subtitles.is_some() => {
                let words = c.title.as_ref().map_or(0, |t| t.text.split_whitespace().count());
                let through = (at - c.start).0 as f64 / c.duration.0 as f64;
                let words = ((words as f64 * through).round() as usize).clamp(1, words.saturating_sub(1).max(1));
                split_subtitle(&draft.project, id, words, Some(at.as_secs_f64()))?
            }
            _ => edit::split(&draft.project, id, at)?,
        };
        draft.apply(ops)?;
    }
    Ok(draft.ops)
}

fn trim(project: &Project, clip: ClipId, edge: edit::Edge, to: f64) -> Result<Vec<Op>, SessionError> {
    let rate = project.settings.rate;
    let op = edit::trim(project, clip, edge, snap(to, rate), rate.frame())?;
    Ok(vec![op.ok_or(SessionError::Nothing("the clip can't be trimmed further"))?])
}

fn slip(project: &Project, clips: &[ClipId], by: f64) -> Result<Vec<Op>, SessionError> {
    finite(Some(by))?;
    let mut ids = clips.to_vec();
    ids.sort();
    ids.dedup();
    ids.retain(|&id| project.clip(id).is_some());
    if ids.is_empty() {
        return Err(SessionError::Nothing("nothing selected to slip"));
    }
    let rate = project.settings.rate;
    let by = Time::from_frames((by.clamp(-1e6, 1e6) * rate.fps()).round() as i64, rate);
    let ops = edit::slip(project, &ids, by)?.ok_or(SessionError::Nothing("only footage and sound can be slipped; a still, a title or a card is the same throughout"))?;
    if ops.is_empty() {
        return Err(SessionError::Nothing("there is no more of the file that way"));
    }
    Ok(ops)
}

fn roll(project: &Project, clip: ClipId, to: f64) -> Result<Vec<Op>, SessionError> {
    finite(Some(to))?;
    let rate = project.settings.rate;
    let ops = edit::roll(project, clip, snap(to.min(1e6), rate), rate.frame())?.ok_or(SessionError::Nothing("no clip follows right on from that one"))?;
    if ops.is_empty() {
        return Err(SessionError::Nothing("the cut can't move further that way"));
    }
    Ok(ops)
}

fn find_marker(project: &Project, id: MarkerId) -> Result<&Marker, SessionError> {
    Ok(project.markers.iter().find(|m| m.id == id).ok_or(EditError::UnknownMarker(id))?)
}

/// The moment of the footage on at timeline second `at`.
fn moment(project: &Project, at: f64, first: Option<MediaId>) -> Result<(MediaId, Time), SessionError> {
    finite(Some(at))?;
    let found = project.footage_at(snap(at.min(1e6), project.settings.rate), first);
    found.ok_or(SessionError::Nothing("a marker goes with the footage, and there is none there"))
}

/// Whether one of the user's markers is at that moment already.
fn marked(project: &Project, media: MediaId, at: Time, but: Option<MarkerId>) -> bool {
    project.markers.iter().any(|m| Some(m.id) != but && m.cue.is_none() && m.length.is_none() && m.media == media && (m.at - at).0.abs() < near(project).0)
}

fn add_marker(project: &Project, at: f64, media: Option<MediaId>, label: Option<&str>) -> Result<Vec<Op>, SessionError> {
    let (media, at) = match media {
        None => moment(project, at, None)?,
        Some(id) => {
            let file = project.media.get(&id).ok_or(EditError::UnknownMedia(id))?;
            if !(0.0..=file.duration.as_secs_f64()).contains(&at) {
                return Err(SessionError::Nothing("that is outside the file"));
            }
            (id, Time::from_secs_f64(at).min(file.duration))
        }
    };
    if marked(project, media, at, None) {
        return Err(SessionError::Nothing("there is a marker there already"));
    }
    let taken = |name: &str| project.markers.iter().any(|m| m.label == name);
    let label = label.map(str::trim).filter(|l| !l.is_empty()).map_or_else(
        || (1..).map(|n| format!("Marker {n}")).find(|n| !taken(n)).expect("there are more numbers than markers"),
        str::to_string,
    );
    Ok(vec![Op::AddMarker { marker: Marker { id: MarkerId(project.new_id()), media, at, label, cue: None, length: None } }])
}

fn set_marker(project: &Project, id: MarkerId, label: Option<&str>, to: Option<f64>) -> Result<Vec<Op>, SessionError> {
    let old = find_marker(project, id)?;
    if old.cue.is_some() || old.length.is_some() {
        return Err(SessionError::Nothing("that marker belongs to the script"));
    }
    let (media, at) = to.map_or(Ok((old.media, old.at)), |to| moment(project, to, Some(old.media)))?;
    if to.is_some() && marked(project, media, at, Some(id)) {
        return Err(SessionError::Nothing("there is a marker there already"));
    }
    let label = label.map(str::trim).filter(|l| !l.is_empty()).unwrap_or(&old.label).to_string();
    let new = Marker { media, at, label, ..old.clone() };
    Ok(if new == *old { Vec::new() } else { vec![Op::RemoveMarker { id }, Op::AddMarker { marker: new }] })
}

fn move_clips(project: &Project, clips: &[ClipId], by: f64, track: Option<TrackId>) -> Result<Vec<Op>, SessionError> {
    let found: Vec<(TrackId, Time)> =
        clips.iter().filter_map(|&id| project.clip(id)).map(|(t, c)| (t.id, c.start)).collect();
    let Some(&(first_track, first)) = found.iter().min_by_key(|(_, start)| *start) else {
        return Err(SessionError::Nothing("nothing selected to move"));
    };
    if track.is_some() && found.iter().any(|(t, _)| *t != first_track) {
        return Err(SessionError::Nothing("move clips from one track at a time to change track"));
    }
    // Land the earliest clip on a frame; the others keep their spacing.
    let rate = project.settings.rate;
    let by = snap(first.as_secs_f64() + by, rate) - first;
    let ops = edit::move_clips(project, clips, by, track)?;
    if ops.is_empty() {
        return Err(SessionError::Nothing("the clips can't move there"));
    }
    Ok(ops)
}

fn restore(project: &Project, media: MediaId, from: f64, to: f64, at: Option<f64>) -> Result<Vec<Op>, SessionError> {
    if !(from.is_finite() && to.is_finite() && from < to) {
        return Err(SessionError::Nothing("say which stretch to bring back"));
    }
    let (from, to) = (Time::from_secs_f64(from), Time::from_secs_f64(to));
    // A frame's slack, so a stretch read off the timeline finds its cut, and
    // close to the cut's edge means all the way to it.
    let slack = project.settings.rate.frame();
    let near = Time::from_secs_f64(at.filter(|t| t.is_finite()).unwrap_or(0.0));
    let cut = edit::find_cut(project, media, from, to, near, slack).ok_or(SessionError::Nothing("nothing was cut there"))?;
    let from = if from - cut.from < slack { cut.from } else { from };
    let to = if cut.to - to < slack { cut.to } else { to };
    Ok(edit::restore(project, &cut, from, to))
}

fn delete(project: &Project, clips: &[ClipId]) -> Result<Vec<Op>, SessionError> {
    let mut draft = Draft::new(project);
    for &id in clips {
        if draft.project.clip(id).is_some() {
            draft.apply([Op::RemoveClip { id }])?;
        }
    }
    if draft.ops.is_empty() {
        return Err(SessionError::Nothing("nothing selected to delete"));
    }
    Ok(draft.ops)
}

fn ripple_delete(project: &Project, clips: &[ClipId]) -> Result<Vec<Op>, SessionError> {
    // The tracks that aren't locked would close up around it otherwise.
    if let Some((track, _)) = clips.iter().filter_map(|&id| project.clip(id)).find(|(t, _)| t.locked) {
        return Err(SessionError::Locked(track.name.clone()));
    }
    let mut ranges: Vec<(Time, Time)> =
        clips.iter().filter_map(|&id| project.clip(id)).map(|(_, c)| (c.start, c.end())).collect();
    if ranges.is_empty() {
        return Err(SessionError::Nothing("nothing selected to delete"));
    }
    // Merge overlapping or touching ranges, then remove the latest first
    // so earlier ranges keep their times.
    ranges.sort();
    let mut merged: Vec<(Time, Time)> = Vec::new();
    for (s, e) in ranges {
        match merged.last_mut() {
            Some(last) if s <= last.1 => last.1 = last.1.max(e),
            _ => merged.push((s, e)),
        }
    }
    let mut draft = Draft::new(project);
    for &(s, e) in merged.iter().rev() {
        let ops = edit::ripple_delete(&draft.project, s, e)?;
        draft.apply(ops)?;
    }
    Ok(draft.ops)
}

fn detach_sound(project: &Project, clips: &[ClipId]) -> Result<Vec<Op>, SessionError> {
    let mut draft = Draft::new(project);
    // Sounds that were crossfaded with the clip before.
    let mut crossed = Vec::new();
    for &id in clips {
        let Some((track, clip)) = draft.project.clip(id) else { continue };
        let has_audio = draft.project.has_sound(clip);
        if track.kind != TrackKind::Video || !clip.sound || !has_audio {
            continue;
        }
        let (start, end) = (clip.start, clip.end());
        let across = clip.enter.is_some() && track.clips.iter().any(|c| c.end() == start);
        let free = draft.project.tracks.iter().find(|t| {
            t.kind == TrackKind::Audio && !t.locked && t.clips.iter().all(|c| c.end() <= start || c.start >= end)
        });
        let target = match free {
            Some(t) => t.id,
            None => {
                let name = next_track_name(&draft.project, TrackKind::Audio);
                let index = draft.project.tracks.len();
                draft.add_track(TrackKind::Audio, name, index)?
            }
        };
        let ops = edit::detach_sound(&draft.project, id, target)?;
        if across {
            crossed.extend(ops.iter().flat_map(Op::created_ids).map(ClipId));
        }
        draft.apply(ops)?;
    }
    if draft.ops.is_empty() {
        return Err(SessionError::Nothing("no selected video clip has sound to detach"));
    }
    // Detached without the one before, there is nothing to crossfade with,
    // and fading in by itself would leave a dip.
    for id in crossed {
        let Some((track, clip)) = draft.project.clip(id) else { continue };
        if !track.clips.iter().any(|c| c.end() == clip.start) {
            let op = Op::SetClip { track: track.id, clip: Clip { enter: None, ..clip.clone() } };
            draft.apply([op])?;
        }
    }
    Ok(draft.ops)
}
