//! The project: media, tracks and clips, and the primitive operations that are
//! the only way to change them. Every op returns its inverse, which is what
//! undo, agent changesets and autosave are built on.

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::beats::Beat;
use super::card::Card;
use super::scene::{Scene, SceneLayer};
use super::look::CardLook;
use super::keys::Keys;
use super::speed::Speed;
use super::subtitles::{Spoken, Subtitles};
use super::time::{Rate, Time};
use super::grade::Grade;
use super::title::{Color, Title};
use super::transition::Transition;
use super::zoom::{self, Mount, Zoom};
use super::cursor::Cursor;

/// 2 added scripts, 3 titles, whose clips have no media, 4 transitions,
/// 5 speeds, 6 colour, 7 keyframes, 8 subtitles, 9 cards,
/// 10 more kinds of them, 11 how they look, 12 their beats and cues,
/// 13 scenes, 14 shorts, 15 whole pictures over a blurred copy, 16 the words
/// of subtitles, 17 tracks lowered under the others, 18 thumbnails, 19 cut-outs,
/// 20 zooms and backgrounds, and 21 drawn cursors.
pub const FORMAT_VERSION: u32 = 21;

/// Ids fit in 53 bits so they survive a round trip through JavaScript
/// numbers in the UI.
const ID_MASK: u64 = (1 << 53) - 1;

/// A random id. Random rather than counted, so changesets prepared
/// separately (by an agent, or two agents at once) never hand out the same
/// id, and undo has no counter to restore. At 53 bits, a project with 100,000
/// ids has about a one-in-two-million chance of any collision, and
/// [`Project::new_id`] retries one anyway.
fn random_id() -> u64 {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    // `RandomState` is seeded from the OS once per thread and differs per
    // instance, so hashing a counter gives unpredictable ids without a
    // dependency.
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    h.finish() & ID_MASK
}

macro_rules! id {
    ($name:ident, $prefix:literal) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub u64);

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!($prefix, "{}"), self.0)
            }
        }
    };
}

id!(MediaId, "media-");
id!(TrackId, "track-");
id!(ClipId, "clip-");
id!(ScriptId, "script-");
id!(MarkerId, "marker-");
id!(ShortId, "short-");

impl MediaId {
    /// What the clip of a title or a card has for media. No file ever gets this id.
    pub const NONE: Self = Self(0);
}

/// A moment in a media file worth finding on the timeline, such as where a
/// script's cue falls. Kept in the media's own time, so it moves with the
/// clips that show that moment however the timeline is cut, and shows
/// wherever one does.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Marker {
    pub id: MarkerId,
    pub media: MediaId,
    pub at: Time,
    pub label: String,
    /// The script cue it stands for, if any.
    #[serde(default)]
    pub cue: Option<CueRef>,
    /// For a placeholder: how long the shot it holds a place for runs, in
    /// timeline time from the marker. Placeholders sit on the video track
    /// above the footage and never render; the picture below shows until
    /// a clip fills them.
    #[serde(default)]
    pub length: Option<Time>,
}

/// What a script's cue asks of the edit (see the plan's script pipeline).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CueKind {
    /// Already in the footage, such as "holding the Kindle".
    Performance,
    /// Words on screen.
    Text,
    /// A card from a template: a link, a name, an end card.
    Card,
    /// A map zoom, diagram or image composition.
    Illustration,
    /// A screen recording or screenshot the user supplies.
    Screen,
    /// A beat or pause: changes timing, not what's seen.
    Pacing,
    /// A photo or clip the user supplies.
    Asset,
}

/// Which cue of a script: by its text, and which of the cues with that text
/// it is (from 0). Numbers change as cues are added before it; this only
/// changes when the cue's own words do.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CueKey {
    pub script: ScriptId,
    pub text: String,
    pub occurrence: usize,
}

/// What an agent decided a cue is. Kept with the project, so the script's
/// Markdown stays as the user wrote it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CueClass {
    pub kind: CueKind,
    /// What will be done for it, in a few words, for the cue sheet.
    pub plan: String,
    /// For a pacing cue, the silence to keep there, in seconds.
    #[serde(default)]
    pub hold: Option<f64>,
    /// For a screen or asset cue, how long the shot runs, in seconds.
    #[serde(default)]
    pub length: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CueEntry {
    #[serde(flatten)]
    pub key: CueKey,
    #[serde(flatten)]
    pub class: CueClass,
}

/// A cue in a script: its number, counting from 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CueRef {
    pub script: ScriptId,
    pub number: usize,
}

/// A script, as the Markdown it was written in (see [`crate::script`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptDoc {
    pub id: ScriptId,
    pub name: String,
    pub source: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub width: u32,
    pub height: u32,
    pub rate: Rate,
    pub sample_rate: u32,
    /// The user picked the size and rate, so the first video doesn't.
    #[serde(default)]
    pub chosen: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self { width: 1920, height: 1080, rate: Rate { num: 30, den: 1 }, sample_rate: 48_000, chosen: false }
    }
}

/// A source file. Times inside it are on its own zero-based timeline, the
/// same one the preview decoder uses.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Media {
    pub id: MediaId,
    pub path: PathBuf,
    pub duration: Time,
    pub has_video: bool,
    pub has_audio: bool,
    /// A picture that doesn't move, such as a photo or a logo. Clips of it
    /// can be any length; `duration` is only what a new one starts with.
    #[serde(default)]
    pub still: bool,
    /// Width over height as displayed, when it was read on import.
    #[serde(default)]
    pub aspect: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TrackKind {
    /// Stacked: a clip is drawn over those on the tracks below it. A clip
    /// here also plays its media's own sound, unless that was detached.
    Video,
    /// Music, voice-over and detached sound, all mixed together.
    Audio,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Track {
    pub id: TrackId,
    pub kind: TrackKind,
    pub name: String,
    /// Its sound isn't heard.
    #[serde(default)]
    pub muted: bool,
    /// Its picture isn't seen, for a video track.
    #[serde(default)]
    pub hidden: bool,
    /// Its clips can't be changed, and stay put when others close or open
    /// gaps.
    #[serde(default)]
    pub locked: bool,
    /// How much its sound drops while other tracks are heard, in decibels, as
    /// music does under speech: 0 to [`Track::MOST_DUCK`].
    #[serde(default, skip_serializing_if = "is_zero")]
    pub duck: f64,
    /// How its lines look, for the video track that holds the subtitles.
    /// Only titles go on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitles: Option<Subtitles>,
    /// Sorted by start, never overlapping. Gaps are just space between clips.
    pub clips: Vec<Clip>,
}

fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

/// A span of media, a title, a card or a scene, placed on a track.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Clip {
    pub id: ClipId,
    /// [`MediaId::NONE`] for a title, a card or a scene.
    pub media: MediaId,
    /// Where the clip starts on the timeline.
    pub start: Time,
    /// Where the part of the media it plays starts, in the media.
    pub source_in: Time,
    /// How long it is on the timeline.
    pub duration: Time,
    /// How fast it plays, and which way.
    #[serde(default, skip_serializing_if = "Speed::is_normal")]
    pub speed: Speed,
    /// Whether the clip plays its media's own sound. Picture and sound travel
    /// together, so cuts keep them in sync; detaching the sound moves it to a
    /// clip of its own on an audio track and sets this to false. Always true
    /// on audio tracks.
    #[serde(default = "yes")]
    pub sound: bool,
    /// How loud that sound is.
    #[serde(default)]
    pub level: Level,
    /// Where and how its picture is drawn, on a video track.
    #[serde(default)]
    pub placement: Placement,
    /// How that picture's colours are changed.
    #[serde(default, skip_serializing_if = "Grade::is_neutral")]
    pub grade: Grade,
    /// Its subject is cut out of what is behind it, for one that holds still
    /// (see [`Project::cut_out`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut_out: Option<CutOut>,
    /// Where it moves in on a part of its picture, for footage and images: in
    /// order, and none over another.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub zooms: Vec<Zoom>,
    /// The background its picture is set on, for footage and images.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mount: Option<Mount>,
    /// How the pointer is drawn over it, for a recording made without it.
    #[serde(default, skip_serializing_if = "Cursor::is_usual")]
    pub cursor: Cursor,
    /// The words it shows, for a title, which has no media.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<Title>,
    /// What it shows, for a card, which has no media either.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<Card>,
    /// What it draws, for a scene, which has no media either.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<Box<Scene>>,
    /// How it comes on, from the clip before it when they meet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enter: Option<Transition>,
    /// How it goes off, unless the clip that follows right on says how that
    /// one comes on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<Transition>,
    /// What of it changes as it plays.
    #[serde(default, skip_serializing_if = "Keys::is_empty")]
    pub keys: Keys,
    /// The speech it puts in words, for a subtitle made from a transcript.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spoken: Option<Spoken>,
    /// The script's cue it was made for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cue: Option<CueKey>,
}

/// Where and how a clip's picture is drawn in the frame. The default fits
/// the whole picture inside the frame, in the middle.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Placement {
    /// How far the picture's middle is from the frame's: right by this many
    /// frame widths, and down by this many frame heights.
    pub x: f64,
    pub y: f64,
    /// Its size, where 1 fits it inside the frame.
    pub scale: f64,
    /// Degrees clockwise.
    pub rotation: f64,
    /// 1 is solid and 0 can't be seen.
    pub opacity: f64,
    pub crop: Crop,
    /// What it leaves of the frame is filled with a blurred, larger copy of
    /// it, for footage.
    pub backdrop: bool,
}

/// How the subject of a picture, such as the person in it, is cut out.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CutOut {
    /// How wide the line around it is, as a part of the picture's height;
    /// 0 for none.
    pub outline: f64,
    pub color: Color,
}

impl Default for CutOut {
    fn default() -> Self {
        Self { outline: 0.0, color: Color::WHITE }
    }
}

impl CutOut {
    pub const WIDEST: f64 = 0.05;
}

/// How much of a picture is cut off at each side, as parts of its width or
/// height. What is left stays where it was.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Crop {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

impl Default for Placement {
    fn default() -> Self {
        Self { x: 0.0, y: 0.0, scale: 1.0, rotation: 0.0, opacity: 1.0, crop: Crop::default(), backdrop: false }
    }
}

impl Placement {
    pub const SMALLEST: f64 = 0.01;
    pub const LARGEST: f64 = 20.0;
    /// How far off the frame a picture's middle can go, in frames.
    pub const FARTHEST: f64 = 10.0;
    /// The most a crop leaves out across or down, so something is left.
    pub const MOST_CROPPED: f64 = 0.99;

    /// The nearest placement that is allowed. Expects finite numbers.
    pub fn clamped(self) -> Self {
        let side = |v: f64| v.clamp(0.0, Self::MOST_CROPPED);
        // Of two sides that cross, the second gives way.
        let pair = |a: f64, b: f64| (side(a), side(b).min(Self::MOST_CROPPED - side(a)));
        let (left, right) = pair(self.crop.left, self.crop.right);
        let (top, bottom) = pair(self.crop.top, self.crop.bottom);
        // -180 to 180, so turning round and round doesn't add up.
        let rotation = if self.rotation.abs() <= 180.0 { self.rotation } else { (self.rotation + 180.0).rem_euclid(360.0) - 180.0 };
        Self {
            x: self.x.clamp(-Self::FARTHEST, Self::FARTHEST),
            y: self.y.clamp(-Self::FARTHEST, Self::FARTHEST),
            scale: self.scale.clamp(Self::SMALLEST, Self::LARGEST),
            rotation,
            opacity: self.opacity.clamp(0.0, 1.0),
            crop: Crop { left, top, right, bottom },
            backdrop: self.backdrop,
        }
    }

    pub fn is_finite(&self) -> bool {
        let Crop { left, top, right, bottom } = self.crop;
        [self.x, self.y, self.scale, self.rotation, self.opacity, left, top, right, bottom].iter().all(|v| v.is_finite())
    }

    pub(super) fn valid(&self) -> bool {
        self.is_finite() && self.clamped() == *self
    }

    /// The picture's width and height as parts of the frame's, before it is
    /// cropped or turned, for a picture and a frame of these shapes (width
    /// over height).
    pub fn size(&self, picture: f64, frame: f64) -> (f64, f64) {
        let (w, h) = if picture > frame { (1.0, frame / picture) } else { (picture / frame, 1.0) };
        (w * self.scale, h * self.scale)
    }

    /// Whether a solid picture placed like this fills the frame, so nothing
    /// below it shows. Within about a pixel, as shapes are rarely exact.
    pub fn covers(&self, picture: f64, frame: f64) -> bool {
        let (w, h) = self.size(picture, frame);
        let reaches = |size: f64, off: f64| size / 2.0 - off.abs() >= 0.499;
        self.opacity >= 1.0 && self.rotation == 0.0 && self.crop == Crop::default() && reaches(w, self.x) && reaches(h, self.y)
    }
}

/// How loud a clip's sound is: its volume, and how long it takes to fade in
/// and out at its ends.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Level {
    /// Decibels; 0 leaves it as recorded, and [`Level::SILENT`] is silence.
    pub gain: f64,
    pub fade_in: Time,
    pub fade_out: Time,
}

impl Level {
    pub const SILENT: f64 = -60.0;
    pub const LOUDEST: f64 = 24.0;

    /// What the volume multiplies samples by.
    pub fn factor(&self) -> f64 {
        if self.gain <= Self::SILENT { 0.0 } else { 10f64.powf(self.gain / 20.0) }
    }

    fn valid(&self) -> bool {
        (Self::SILENT..=Self::LOUDEST).contains(&self.gain) && self.fade_in >= Time::ZERO && self.fade_out >= Time::ZERO
    }
}

fn yes() -> bool {
    true
}

impl Clip {
    pub fn end(&self) -> Time {
        self.start + self.duration
    }

    /// Whether Montague draws its picture, as for a title, a card or a scene,
    /// rather than it coming from a file.
    pub fn is_drawn(&self) -> bool {
        self.title.is_some() || self.card.is_some() || self.scene.is_some()
    }

    /// The photo in it, for a photo card that has one.
    pub fn photo(&self) -> Option<MediaId> {
        self.card.as_ref().and_then(|c| c.picture)
    }

    /// Whether it shows or plays anything of the file `media`.
    pub fn uses(&self, media: MediaId) -> bool {
        self.media == media || self.photo() == Some(media) || self.mount.and_then(|m| m.picture()) == Some(media) || self.scene.iter().any(|s| s.pictures().any(|p| p == media))
    }

    /// The media time shown at timeline time `t`, if the clip covers it.
    pub fn source_at(&self, t: Time) -> Option<Time> {
        (self.start <= t && t < self.end()).then(|| self.media_at(t))
    }
}

impl Track {
    /// The most a track is lowered under the others, in decibels.
    pub const MOST_DUCK: f64 = 40.0;

    /// An empty track.
    pub fn new(id: TrackId, kind: TrackKind, name: impl Into<String>) -> Self {
        Self { id, kind, name: name.into(), muted: false, hidden: false, locked: false, duck: 0.0, subtitles: None, clips: Vec::new() }
    }

    pub fn clip_at(&self, t: Time) -> Option<&Clip> {
        let i = self.clips.partition_point(|c| c.start <= t);
        self.clips[..i].last().filter(|c| t < c.end())
    }

    pub fn end(&self) -> Time {
        self.clips.last().map_or(Time::ZERO, Clip::end)
    }

    /// Where `clip` would go, or the clip it would overlap.
    fn slot_for(&self, clip: &Clip) -> Result<usize, ClipId> {
        let i = self.clips.partition_point(|c| c.start < clip.start);
        if let Some(prev) = i.checked_sub(1).map(|p| &self.clips[p])
            && prev.end() > clip.start
        {
            return Err(prev.id);
        }
        if let Some(next) = self.clips.get(i)
            && next.start < clip.end()
        {
            return Err(next.id);
        }
        Ok(i)
    }
}

/// Another timeline of the project beside the full video's, such as one for
/// a vertical video made from parts of it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Short {
    pub id: ShortId,
    pub name: String,
    /// A picture rather than a video: see [`super::thumbnail`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub thumbnail: bool,
    /// While this short is open, the full video's: see [`Project::on`].
    pub settings: Settings,
    pub tracks: Vec<Track>,
}

/// The settings and tracks are those of the open timeline, which is what is
/// edited, played and exported.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub version: u32,
    /// The short whose timeline is open, or none for the full video's. The
    /// two have then traded places: the full video's settings and tracks are
    /// in the short's entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<ShortId>,
    /// In the order the user sees them.
    #[serde(default)]
    pub shorts: Vec<Short>,
    pub settings: Settings,
    /// How its cards look.
    #[serde(default)]
    pub look: CardLook,
    pub media: BTreeMap<MediaId, Media>,
    /// Top to bottom.
    pub tracks: Vec<Track>,
    /// In the order the user sees them.
    #[serde(default)]
    pub scripts: Vec<ScriptDoc>,
    /// In the order they were added.
    #[serde(default)]
    pub markers: Vec<Marker>,
    /// What each classified script cue is.
    #[serde(default)]
    pub cues: Vec<CueEntry>,
}

impl Default for Project {
    fn default() -> Self {
        Self { version: FORMAT_VERSION, on: None, shorts: Vec::new(), settings: Settings::default(), look: CardLook::default(), media: BTreeMap::new(), tracks: Vec::new(), scripts: Vec::new(), markers: Vec::new(), cues: Vec::new() }
    }
}

/// One primitive change. Higher-level edits (split, ripple delete) are lists
/// of these, applied as a [`Transaction`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum Op {
    AddMedia { media: Media },
    RemoveMedia { id: MediaId },
    /// Replaces a source file, such as with where it is now.
    SetMedia { media: Media },
    /// Inserts a whole track (with any clips) at `index`.
    AddTrack { index: usize, track: Track },
    RemoveTrack { id: TrackId },
    /// Its name and switches; the clips are left alone.
    SetTrack {
        id: TrackId,
        name: String,
        muted: bool,
        hidden: bool,
        locked: bool,
        #[serde(default)]
        duck: f64,
    },
    /// How a track's subtitles look, and what they leave out.
    SetSubtitles { track: TrackId, subtitles: Option<Subtitles> },
    AddClip { track: TrackId, clip: Clip },
    RemoveClip { id: ClipId },
    /// Replaces the clip with the same id, possibly on another track: trims,
    /// moves and slips are all this.
    SetClip { track: TrackId, clip: Clip },
    SetSettings { settings: Settings },
    /// How the project's cards look.
    SetLook { look: CardLook },
    AddScript { index: usize, script: ScriptDoc },
    RemoveScript { id: ScriptId },
    /// Replaces the script with the same id: its name, its text, or both.
    SetScript { script: ScriptDoc },
    AddMarker { marker: Marker },
    RemoveMarker { id: MarkerId },
    /// Classifies a script's cue, or with no class forgets it.
    SetCue { key: CueKey, class: Option<CueClass> },
    /// Opens a short's timeline, or the full video's. The ops after it are
    /// for that one.
    Open { short: Option<ShortId> },
    AddShort { index: usize, short: Short },
    /// Not while it is open.
    RemoveShort { id: ShortId },
    RenameShort { id: ShortId, name: String },
}

impl Op {
    /// Ids of the things this op brings into being, in order.
    pub fn created_ids(&self) -> Vec<u64> {
        match self {
            Op::AddMedia { media } => vec![media.id.0],
            Op::AddTrack { track, .. } => std::iter::once(track.id.0).chain(track.clips.iter().map(|c| c.id.0)).collect(),
            Op::AddClip { clip, .. } => vec![clip.id.0],
            Op::AddScript { script, .. } => vec![script.id.0],
            Op::AddMarker { marker } => vec![marker.id.0],
            Op::AddShort { short, .. } => std::iter::once(short.id.0).chain(short.tracks.iter().flat_map(|t| std::iter::once(t.id.0).chain(t.clips.iter().map(|c| c.id.0)))).collect(),
            _ => Vec::new(),
        }
    }

    /// The op with every id it mentions passed through `f`.
    pub fn map_ids(self, f: &dyn Fn(u64) -> u64) -> Op {
        let media = |id: MediaId| MediaId(f(id.0));
        let clip = |c: Clip| Clip { id: ClipId(f(c.id.0)), media: media(c.media), spoken: c.spoken.map(|s| s.map_media(&media)), mount: c.mount.map(|m| m.map_media(media)), card: c.card.map(|c| Card { picture: c.picture.map(media), beats: c.beats.into_iter().map(|b| b.map(|b| Beat { media: media(b.media), ..b })).collect(), ..c }), scene: c.scene.map(|s| Box::new(Scene { layers: s.layers.into_iter().map(|l| SceneLayer { media: l.media.map(media), ..l }).collect(), ..*s })), cue: c.cue.map(|k| CueKey { script: ScriptId(f(k.script.0)), ..k }), ..c };
        let subtitles = |s: Option<Subtitles>| s.map(|s| s.map_media(&media));
        let on_track = |t: Track| Track { id: TrackId(f(t.id.0)), clips: t.clips.into_iter().map(clip).collect(), subtitles: subtitles(t.subtitles), ..t };
        let short = |id: ShortId| ShortId(f(id.0));
        match self {
            Op::AddMedia { media } => Op::AddMedia { media: Media { id: MediaId(f(media.id.0)), ..media } },
            Op::RemoveMedia { id } => Op::RemoveMedia { id: MediaId(f(id.0)) },
            Op::SetMedia { media } => Op::SetMedia { media: Media { id: MediaId(f(media.id.0)), ..media } },
            Op::AddTrack { index, track } => Op::AddTrack {
                index,
                track: on_track(track),
            },
            Op::RemoveTrack { id } => Op::RemoveTrack { id: TrackId(f(id.0)) },
            Op::SetTrack { id, name, muted, hidden, locked, duck } => Op::SetTrack { id: TrackId(f(id.0)), name, muted, hidden, locked, duck },
            Op::SetSubtitles { track, subtitles: s } => Op::SetSubtitles { track: TrackId(f(track.0)), subtitles: subtitles(s) },
            Op::AddClip { track, clip: c } => Op::AddClip { track: TrackId(f(track.0)), clip: clip(c) },
            Op::RemoveClip { id } => Op::RemoveClip { id: ClipId(f(id.0)) },
            Op::SetClip { track, clip: c } => Op::SetClip { track: TrackId(f(track.0)), clip: clip(c) },
            Op::SetSettings { settings } => Op::SetSettings { settings },
            Op::SetLook { look } => Op::SetLook { look },
            Op::AddScript { index, script } => Op::AddScript { index, script: ScriptDoc { id: ScriptId(f(script.id.0)), ..script } },
            Op::RemoveScript { id } => Op::RemoveScript { id: ScriptId(f(id.0)) },
            Op::SetScript { script } => Op::SetScript { script: ScriptDoc { id: ScriptId(f(script.id.0)), ..script } },
            Op::AddMarker { marker } => Op::AddMarker {
                marker: Marker {
                    id: MarkerId(f(marker.id.0)),
                    media: MediaId(f(marker.media.0)),
                    cue: marker.cue.map(|c| CueRef { script: ScriptId(f(c.script.0)), ..c }),
                    ..marker
                },
            },
            Op::RemoveMarker { id } => Op::RemoveMarker { id: MarkerId(f(id.0)) },
            Op::SetCue { key, class } => Op::SetCue { key: CueKey { script: ScriptId(f(key.script.0)), ..key }, class },
            Op::Open { short: id } => Op::Open { short: id.map(short) },
            Op::AddShort { index, short: s } => Op::AddShort { index, short: Short { id: short(s.id), tracks: s.tracks.into_iter().map(on_track).collect(), ..s } },
            Op::RemoveShort { id } => Op::RemoveShort { id: short(id) },
            Op::RenameShort { id, name } => Op::RenameShort { id: short(id), name },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditError {
    UnknownMedia(MediaId),
    UnknownTrack(TrackId),
    UnknownClip(ClipId),
    DuplicateId(u64),
    MediaInUse(MediaId),
    Overlap { clip: ClipId, with: ClipId },
    BadRange(ClipId),
    BadTitle(ClipId),
    BadCard(ClipId),
    /// A zoom or a background on what can't have one, or a background that
    /// isn't a still image.
    BadBackground(ClipId),
    WrongTrackKind { clip: ClipId, track: TrackId },
    /// Only titles go on the track with the subtitles.
    NotASubtitle(ClipId),
    BadTrackIndex(usize),
    BadSettings,
    BadLook,
    /// The scene can't be drawn: why.
    BadScene(String),
    BadMedia(MediaId),
    InvalidTrack(TrackId),
    UnknownScript(ScriptId),
    BadScriptIndex(usize),
    UnknownMarker(MarkerId),
    BadMarker(MarkerId),
    /// The script has no cue with this text (any more).
    UnknownCue(String),
    UnknownShort(ShortId),
    BadShortIndex(usize),
    ShortOpen(ShortId),
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EditError::UnknownMedia(id) => write!(f, "no media {id}"),
            EditError::UnknownTrack(id) => write!(f, "no track {id}"),
            EditError::UnknownClip(id) => write!(f, "no clip {id}"),
            EditError::DuplicateId(id) => write!(f, "id {id} is already used"),
            EditError::MediaInUse(id) => write!(f, "{id} is still used by clips"),
            EditError::Overlap { clip, with } => write!(f, "{clip} would overlap {with}"),
            EditError::BadRange(id) => write!(f, "{id} has an empty range or one outside its media"),
            EditError::BadTitle(id) => write!(f, "{id} has a title that can't be drawn"),
            EditError::BadCard(id) => write!(f, "{id} has a card that can't be drawn"),
            EditError::BadScene(why) => write!(f, "{why}"),
            EditError::WrongTrackKind { clip, track } => write!(f, "{clip}'s media has nothing to play on {track}"),
            EditError::BadBackground(id) => write!(f, "{id} can't have that zoom or background"),
            EditError::NotASubtitle(_) => write!(f, "only subtitles go on the subtitles track"),
            EditError::BadTrackIndex(i) => write!(f, "no track position {i}"),
            EditError::BadLook => write!(f, "cards can't look like that"),
            EditError::BadSettings => write!(f, "settings need a size, an exact frame rate and a sample rate"),
            EditError::BadMedia(id) => write!(f, "{id} needs a duration and a video or audio stream"),
            EditError::InvalidTrack(id) => write!(f, "{id} has invalid clips"),
            EditError::UnknownScript(id) => write!(f, "no script {id}"),
            EditError::BadScriptIndex(i) => write!(f, "no script position {i}"),
            EditError::UnknownMarker(id) => write!(f, "no marker {id}"),
            EditError::BadMarker(id) => write!(f, "{id} is outside its media"),
            EditError::UnknownCue(text) => write!(f, "the script has no cue “{text}” any more"),
            EditError::UnknownShort(_) => write!(f, "that short is gone"),
            EditError::BadShortIndex(i) => write!(f, "no short position {i}"),
            EditError::ShortOpen(id) => write!(f, "{id} is open"),
        }
    }
}

impl std::error::Error for EditError {}

impl Project {
    /// A fresh id not used by anything in this project.
    pub fn new_id(&self) -> u64 {
        loop {
            let id = random_id();
            if id != 0 && !self.id_in_use(id) {
                return id;
            }
        }
    }

    pub fn track(&self, id: TrackId) -> Option<&Track> {
        self.tracks.iter().find(|t| t.id == id)
    }

    fn script_index(&self, id: ScriptId) -> Result<usize, EditError> {
        self.scripts.iter().position(|s| s.id == id).ok_or(EditError::UnknownScript(id))
    }

    pub fn script(&self, id: ScriptId) -> Option<&ScriptDoc> {
        self.scripts.iter().find(|s| s.id == id)
    }

    fn track_index(&self, id: TrackId) -> Result<usize, EditError> {
        self.tracks.iter().position(|t| t.id == id).ok_or(EditError::UnknownTrack(id))
    }

    /// The track and position of a clip.
    pub fn find_clip(&self, id: ClipId) -> Option<(usize, usize)> {
        self.tracks
            .iter()
            .enumerate()
            .find_map(|(ti, t)| t.clips.iter().position(|c| c.id == id).map(|ci| (ti, ci)))
    }

    pub fn clip(&self, id: ClipId) -> Option<(&Track, &Clip)> {
        self.find_clip(id).map(|(t, c)| (&self.tracks[t], &self.tracks[t].clips[c]))
    }

    /// Whether `clip` shows one picture that doesn't move, a still's, a
    /// title's or a card's, so it can be any length.
    pub fn is_still(&self, clip: &Clip) -> bool {
        clip.is_drawn() || self.media.get(&clip.media).is_some_and(|m| m.still)
    }

    /// Whether the subject of `clip` can be cut out: it is footage or an
    /// image, and holds one picture.
    pub fn can_cut_out(&self, clip: &Clip) -> bool {
        !clip.is_drawn() && self.media.get(&clip.media).is_some_and(|m| m.has_video && (m.still || clip.speed.frozen()))
    }

    /// How `clip`'s subject is cut out, when it is.
    pub fn cut_out<'a>(&self, clip: &'a Clip) -> Option<&'a CutOut> {
        clip.cut_out.as_ref().filter(|_| self.can_cut_out(clip))
    }

    /// Whether `clip`'s media has sound to play at its speed, whether or not
    /// the clip plays it.
    pub fn has_sound(&self, clip: &Clip) -> bool {
        !clip.speed.frozen() && self.media.get(&clip.media).is_some_and(|m| m.has_audio)
    }

    /// Length of the timeline: the end of the last clip on any track.
    pub fn duration(&self) -> Time {
        self.tracks.iter().map(Track::end).max().unwrap_or(Time::ZERO)
    }

    /// The tracks of every timeline, the open one's first.
    pub fn all_tracks(&self) -> impl Iterator<Item = &Track> {
        self.tracks.iter().chain(self.shorts.iter().flat_map(|s| &s.tracks))
    }

    fn short_index(&self, id: ShortId) -> Result<usize, EditError> {
        self.shorts.iter().position(|s| s.id == id).ok_or(EditError::UnknownShort(id))
    }

    pub fn short(&self, id: ShortId) -> Option<&Short> {
        self.shorts.iter().find(|s| s.id == id)
    }

    /// Whether the open timeline is a thumbnail's.
    pub fn on_thumbnail(&self) -> bool {
        self.on.and_then(|id| self.short(id)).is_some_and(|s| s.thumbnail)
    }

    /// The full video's settings, whichever timeline is open.
    pub fn full_settings(&self) -> &Settings {
        self.on.and_then(|id| self.short(id)).map_or(&self.settings, |s| &s.settings)
    }

    /// Opens the timeline of `short`, or the full video's. Nothing of the
    /// project changes by it but which timeline edits are made to.
    pub fn open(&mut self, short: Option<ShortId>) -> Result<(), EditError> {
        if short == self.on {
            return Ok(());
        }
        let to = short.map(|id| self.short_index(id)).transpose()?;
        // Back through the full video's, which every short trades with.
        let from = self.on.map(|id| self.short_index(id)).transpose()?;
        for i in [from, to].into_iter().flatten() {
            let s = &mut self.shorts[i];
            std::mem::swap(&mut self.settings, &mut s.settings);
            std::mem::swap(&mut self.tracks, &mut s.tracks);
        }
        self.on = short;
        Ok(())
    }

    fn id_in_use(&self, id: u64) -> bool {
        self.media.contains_key(&MediaId(id))
            || self.all_tracks().any(|t| t.id.0 == id || t.clips.iter().any(|c| c.id.0 == id))
            || self.shorts.iter().any(|s| s.id.0 == id)
            || self.scripts.iter().any(|s| s.id.0 == id)
            || self.markers.iter().any(|m| m.id.0 == id)
    }

    /// What the cue `key` was classified as, if it was.
    pub fn cue_class(&self, key: &CueKey) -> Option<&CueClass> {
        self.cues.iter().find(|c| c.key == *key).map(|c| &c.class)
    }

    /// The clips made for the cue `key`, topmost track first.
    pub fn made_for<'a>(&'a self, key: &'a CueKey) -> impl Iterator<Item = &'a Clip> {
        self.tracks.iter().flat_map(|t| &t.clips).filter(move |c| c.cue.as_ref() == Some(key))
    }

    /// Where on the timeline `marker` shows: wherever a clip playing its
    /// media's sound shows that moment, or its picture when none plays the
    /// sound. Earliest first.
    pub fn marker_times(&self, marker: &Marker) -> Vec<Time> {
        self.moments(marker.media, marker.at)
    }

    /// Where on the timeline the moment `at` of `media` is, as for a marker.
    pub(super) fn moments(&self, media: MediaId, at: Time) -> Vec<Time> {
        let clips = || self.tracks.iter().flat_map(|t| &t.clips).filter(|c| c.media == media);
        let heard = clips().any(|c| c.sound);
        let mut times: Vec<Time> = clips()
            .filter(|c| c.sound || !heard)
            .filter_map(|c| c.shows_at(at))
            .collect();
        times.sort();
        times.dedup();
        times
    }

    /// The moment in the footage that is on at timeline time `t`, for a
    /// marker: the main footage's, or else that of what is over it, or of the
    /// sound. `first` is the file to choose when it is on then.
    pub(super) fn footage_at(&self, t: Time, first: Option<MediaId>) -> Option<(MediaId, Time)> {
        let lowest = self.tracks.iter().rev().filter(|t| t.kind == TrackKind::Video);
        let on = lowest.chain(self.tracks.iter().filter(|t| t.kind == TrackKind::Audio)).flat_map(|track| &track.clips).filter(|c| c.start <= t && t < c.end());
        let near = self.settings.rate.frame().0 / 2;
        let found: Vec<_> = on
            .filter_map(|c| {
                let at = c.media_at(t).min(c.source_out() - Time(1));
                let media = self.media.get(&c.media)?;
                // Not a picture whose sound is somewhere else.
                let shows = at >= Time::ZERO && at <= media.duration && self.moments(c.media, at).iter().any(|m| (*m - t).0.abs() <= near);
                shows.then_some((c.media, at))
            })
            .collect();
        found.iter().find(|(m, _)| Some(*m) == first).or(found.first()).copied()
    }

    /// Whether something fills placeholder `marker` wherever it shows:
    /// another file's picture covers the whole of its length there. Titles
    /// and cards over it don't count.
    pub fn filled(&self, marker: &Marker) -> bool {
        let Some(length) = marker.length else { return false };
        let times = self.marker_times(marker);
        !times.is_empty()
            && times.iter().all(|&start| {
                let end = start + length;
                let mut covered = start;
                let mut spans: Vec<(Time, Time)> = self
                    .tracks
                    .iter()
                    .filter(|t| t.kind == TrackKind::Video)
                    .flat_map(|t| &t.clips)
                    .filter(|c| !c.is_drawn() && c.media != marker.media && c.end() > start && c.start < end)
                    .map(|c| (c.start, c.end()))
                    .collect();
                spans.sort();
                for (s, e) in spans {
                    if s > covered {
                        break;
                    }
                    covered = covered.max(e);
                }
                covered >= end
            })
    }

    fn check_marker(&self, marker: &Marker) -> Result<(), EditError> {
        let media = self.media.get(&marker.media).ok_or(EditError::UnknownMedia(marker.media))?;
        if marker.at < Time::ZERO || marker.at > media.duration || marker.length.is_some_and(|l| l <= Time::ZERO) {
            return Err(EditError::BadMarker(marker.id));
        }
        Ok(())
    }

    fn check_new_id(&self, id: u64) -> Result<(), EditError> {
        if id == 0 || id > ID_MASK || self.id_in_use(id) {
            return Err(EditError::DuplicateId(id));
        }
        Ok(())
    }

    fn check_clip(&self, clip: &Clip, track: &Track) -> Result<(), EditError> {
        let (kind, track, subtitles) = (track.kind, track.id, track.subtitles.is_some());
        if subtitles && clip.title.is_none() {
            return Err(EditError::NotASubtitle(clip.id));
        }
        // What there is to show and hear, and until when.
        let (has_video, has_audio, media_end) = match (&clip.title, &clip.card) {
            (title, card) if clip.scene.is_some() => {
                let scene = clip.scene.as_ref().expect("just checked");
                if title.is_some() || card.is_some() || clip.media != MediaId::NONE || clip.sound {
                    return Err(EditError::BadScene(format!("{} is a scene and something else", clip.id)));
                }
                scene.check().map_err(EditError::BadScene)?;
                for id in scene.pictures() {
                    let picture = self.media.get(&id).ok_or(EditError::UnknownMedia(id))?;
                    if !picture.still || !picture.has_video {
                        return Err(EditError::BadScene(format!("{id} isn't a still image")));
                    }
                }
                (true, false, None)
            }
            (Some(title), None) => {
                if clip.media != MediaId::NONE || clip.sound || !title.valid() {
                    return Err(EditError::BadTitle(clip.id));
                }
                (true, false, None)
            }
            (title, Some(card)) => {
                if title.is_some() || clip.media != MediaId::NONE || clip.sound || !card.valid() {
                    return Err(EditError::BadCard(clip.id));
                }
                if let Some(id) = card.picture {
                    let photo = self.media.get(&id).ok_or(EditError::UnknownMedia(id))?;
                    if !photo.still || !photo.has_video {
                        return Err(EditError::BadCard(clip.id));
                    }
                }
                (true, false, None)
            }
            (None, None) => {
                let media = self.media.get(&clip.media).ok_or(EditError::UnknownMedia(clip.media))?;
                (media.has_video, media.has_audio, (!media.still).then_some(media.duration))
            }
        };
        // Checked, so absurd values from a file or an agent are rejected
        // rather than overflowing. Clips that pass can use plain arithmetic.
        let source_end = clip.speed.checked_media(clip.duration).and_then(|m| clip.source_in.checked_add(m));
        let end = clip.start.checked_add(clip.duration);
        if clip.duration <= Time::ZERO
            || clip.source_in < Time::ZERO
            || clip.start < Time::ZERO
            || end.is_none()
            || source_end.is_none_or(|e| media_end.is_some_and(|end| e > end))
            || !clip.speed.valid()
            || (media_end.is_none() && !clip.speed.is_normal())
            || !clip.level.valid()
            || !clip.placement.valid()
            || !clip.grade.valid()
            || clip.cut_out.is_some_and(|c| !(0.0..=CutOut::WIDEST).contains(&c.outline))
            || !clip.keys.valid()
            || !zoom::valid(&clip.zooms)
            || clip.mount.is_some_and(|m| !m.valid())
            || !clip.cursor.valid()
            || [clip.enter, clip.exit].iter().flatten().any(|t| !t.valid())
        {
            return Err(EditError::BadRange(clip.id));
        }
        if let Some(id) = clip.mount.and_then(|m| m.picture()) {
            let picture = self.media.get(&id).ok_or(EditError::UnknownMedia(id))?;
            if !picture.still || !picture.has_video {
                return Err(EditError::BadBackground(clip.id));
            }
        }
        if (clip.mount.is_some() || !clip.zooms.is_empty()) && (clip.is_drawn() || kind == TrackKind::Audio) {
            return Err(EditError::BadBackground(clip.id));
        }
        let plays = match kind {
            TrackKind::Video => has_video,
            TrackKind::Audio => has_audio,
        };
        if !plays || (kind == TrackKind::Audio && (!clip.sound || clip.speed.frozen())) {
            return Err(EditError::WrongTrackKind { clip: clip.id, track });
        }
        Ok(())
    }

    /// Applies one op. On error the project is unchanged. Returns the op that
    /// undoes it.
    pub fn apply(&mut self, op: Op) -> Result<Op, EditError> {
        match op {
            Op::AddMedia { media } => {
                check_media(&media)?;
                self.check_new_id(media.id.0)?;
                let id = media.id;
                self.media.insert(id, media);
                Ok(Op::RemoveMedia { id })
            }
            Op::RemoveMedia { id } => {
                if self.all_tracks().any(|t| t.clips.iter().any(|c| c.uses(id))) || self.markers.iter().any(|m| m.media == id) {
                    return Err(EditError::MediaInUse(id));
                }
                let media = self.media.remove(&id).ok_or(EditError::UnknownMedia(id))?;
                Ok(Op::AddMedia { media })
            }
            Op::SetMedia { media } => {
                check_media(&media)?;
                let id = media.id;
                let old = self.media.insert(id, media).ok_or(EditError::UnknownMedia(id));
                let clips = self.all_tracks().flat_map(|t| t.clips.iter().filter(|c| c.uses(id)).map(move |c| (t, c)));
                let fits = old.as_ref().map_err(Clone::clone).and_then(|_| clips.into_iter().try_for_each(|(t, c)| self.check_clip(c, t)))
                    .and_then(|()| self.markers.iter().filter(|m| m.media == id).try_for_each(|m| self.check_marker(m)));
                match (old, fits) {
                    (Ok(old), Ok(())) => Ok(Op::SetMedia { media: old }),
                    (old, fits) => {
                        // Back as it was.
                        match old {
                            Ok(old) => self.media.insert(id, old),
                            Err(_) => self.media.remove(&id),
                        };
                        Err(fits.expect_err("one of them failed"))
                    }
                }
            }
            Op::AddTrack { index, track } => {
                if index > self.tracks.len() {
                    return Err(EditError::BadTrackIndex(index));
                }
                self.check_new_tracks(std::slice::from_ref(&track), HashSet::new())?;
                let id = track.id;
                self.tracks.insert(index, track);
                Ok(Op::RemoveTrack { id })
            }
            Op::RemoveTrack { id } => {
                let index = self.track_index(id)?;
                let track = self.tracks.remove(index);
                Ok(Op::AddTrack { index, track })
            }
            Op::SetTrack { id, name, muted, hidden, locked, duck } => {
                let index = self.track_index(id)?;
                let t = &mut self.tracks[index];
                Ok(Op::SetTrack {
                    id,
                    name: std::mem::replace(&mut t.name, name),
                    muted: std::mem::replace(&mut t.muted, muted),
                    hidden: std::mem::replace(&mut t.hidden, hidden),
                    locked: std::mem::replace(&mut t.locked, locked),
                    duck: std::mem::replace(&mut t.duck, duck),
                })
            }
            Op::SetSubtitles { track, subtitles } => {
                let index = self.track_index(track)?;
                let old = std::mem::replace(&mut self.tracks[index].subtitles, subtitles);
                let t = &self.tracks[index];
                if let Err(e) = check_subtitles(t).and_then(|()| t.clips.iter().try_for_each(|c| self.check_clip(c, t))) {
                    self.tracks[index].subtitles = old;
                    return Err(e);
                }
                Ok(Op::SetSubtitles { track, subtitles: old })
            }
            Op::AddClip { track, clip } => {
                let ti = self.track_index(track)?;
                self.check_clip(&clip, &self.tracks[ti])?;
                self.check_new_id(clip.id.0)?;
                let slot = self.tracks[ti].slot_for(&clip).map_err(|with| EditError::Overlap { clip: clip.id, with })?;
                let id = clip.id;
                self.tracks[ti].clips.insert(slot, clip);
                Ok(Op::RemoveClip { id })
            }
            Op::RemoveClip { id } => {
                let (ti, ci) = self.find_clip(id).ok_or(EditError::UnknownClip(id))?;
                let clip = self.tracks[ti].clips.remove(ci);
                Ok(Op::AddClip { track: self.tracks[ti].id, clip })
            }
            Op::SetClip { track, clip } => {
                let (old_ti, old_ci) = self.find_clip(clip.id).ok_or(EditError::UnknownClip(clip.id))?;
                let ti = self.track_index(track)?;
                self.check_clip(&clip, &self.tracks[ti])?;
                let old = self.tracks[old_ti].clips.remove(old_ci);
                match self.tracks[ti].slot_for(&clip) {
                    Ok(slot) => {
                        self.tracks[ti].clips.insert(slot, clip);
                        Ok(Op::SetClip { track: self.tracks[old_ti].id, clip: old })
                    }
                    Err(with) => {
                        let id = clip.id;
                        self.tracks[old_ti].clips.insert(old_ci, old);
                        Err(EditError::Overlap { clip: id, with })
                    }
                }
            }
            Op::SetSettings { settings } => {
                check_settings(&settings)?;
                let old = std::mem::replace(&mut self.settings, settings);
                Ok(Op::SetSettings { settings: old })
            }
            Op::SetLook { look } => {
                if !look.valid() {
                    return Err(EditError::BadLook);
                }
                Ok(Op::SetLook { look: std::mem::replace(&mut self.look, look) })
            }
            Op::AddScript { index, script } => {
                if index > self.scripts.len() {
                    return Err(EditError::BadScriptIndex(index));
                }
                self.check_new_id(script.id.0)?;
                let id = script.id;
                self.scripts.insert(index, script);
                Ok(Op::RemoveScript { id })
            }
            Op::RemoveScript { id } => {
                let index = self.script_index(id)?;
                let script = self.scripts.remove(index);
                Ok(Op::AddScript { index, script })
            }
            Op::SetScript { script } => {
                let index = self.script_index(script.id)?;
                let old = std::mem::replace(&mut self.scripts[index], script);
                Ok(Op::SetScript { script: old })
            }
            Op::AddMarker { marker } => {
                self.check_marker(&marker)?;
                self.check_new_id(marker.id.0)?;
                let id = marker.id;
                self.markers.push(marker);
                Ok(Op::RemoveMarker { id })
            }
            Op::RemoveMarker { id } => {
                let index = self.markers.iter().position(|m| m.id == id).ok_or(EditError::UnknownMarker(id))?;
                let marker = self.markers.remove(index);
                Ok(Op::AddMarker { marker })
            }
            Op::SetCue { key, class } => {
                self.script_index(key.script)?;
                let at = self.cues.iter().position(|c| c.key == key);
                let old = match (at, class) {
                    (Some(i), Some(class)) => Some(std::mem::replace(&mut self.cues[i].class, class)),
                    (Some(i), None) => Some(self.cues.remove(i).class),
                    (None, Some(class)) => {
                        self.cues.push(CueEntry { key: key.clone(), class });
                        None
                    }
                    (None, None) => None,
                };
                Ok(Op::SetCue { key, class: old })
            }
            Op::Open { short } => {
                let old = self.on;
                self.open(short)?;
                Ok(Op::Open { short: old })
            }
            Op::AddShort { index, short } => {
                if index > self.shorts.len() {
                    return Err(EditError::BadShortIndex(index));
                }
                let id = short.id;
                self.check_new_id(id.0)?;
                check_settings(&short.settings)?;
                self.check_new_tracks(&short.tracks, HashSet::from([id.0]))?;
                self.shorts.insert(index, short);
                Ok(Op::RemoveShort { id })
            }
            Op::RemoveShort { id } => {
                let index = self.short_index(id)?;
                if self.on == Some(id) {
                    return Err(EditError::ShortOpen(id));
                }
                let short = self.shorts.remove(index);
                Ok(Op::AddShort { index, short })
            }
            Op::RenameShort { id, name } => {
                let index = self.short_index(id)?;
                Ok(Op::RenameShort { id, name: std::mem::replace(&mut self.shorts[index].name, name) })
            }
        }
    }

    /// Whether `tracks` could be added: their ids are unused, both in the
    /// project and among themselves and `seen`, and their clips are valid.
    fn check_new_tracks(&self, tracks: &[Track], mut seen: HashSet<u64>) -> Result<(), EditError> {
        for track in tracks {
            for id in std::iter::once(track.id.0).chain(track.clips.iter().map(|c| c.id.0)) {
                self.check_new_id(id)?;
                if !seen.insert(id) {
                    return Err(EditError::DuplicateId(id));
                }
            }
            check_subtitles(track)?;
            for (i, clip) in track.clips.iter().enumerate() {
                self.check_clip(clip, track)?;
                if i > 0 && track.clips[i - 1].end() > clip.start {
                    return Err(EditError::InvalidTrack(track.id));
                }
            }
        }
        Ok(())
    }

    /// Applies ops in order, all or nothing. Returns the inverse transaction.
    pub fn apply_all(&mut self, ops: Vec<Op>) -> Result<Vec<Op>, EditError> {
        let mut inverse = Vec::with_capacity(ops.len());
        for op in ops {
            match self.apply(op) {
                Ok(undo) => inverse.push(undo),
                Err(e) => {
                    for undo in inverse.into_iter().rev() {
                        self.apply(undo).expect("inverse of an applied op applies");
                    }
                    return Err(e);
                }
            }
        }
        inverse.reverse();
        Ok(inverse)
    }

    /// Checks every invariant the ops maintain. Used after loading a file
    /// and by tests.
    pub fn validate(&self) -> Result<(), EditError> {
        check_settings(&self.settings)?;
        if !self.look.valid() {
            return Err(EditError::BadLook);
        }
        let mut ids = HashSet::new();
        let mut claim =
            |id: u64| if id == 0 || id > ID_MASK || !ids.insert(id) { Err(EditError::DuplicateId(id)) } else { Ok(()) };
        for (key, media) in &self.media {
            if *key != media.id {
                return Err(EditError::UnknownMedia(*key));
            }
            check_media(media)?;
            claim(media.id.0)?;
        }
        for script in &self.scripts {
            claim(script.id.0)?;
        }
        for marker in &self.markers {
            claim(marker.id.0)?;
            self.check_marker(marker)?;
        }
        if let Some(id) = self.on {
            self.short_index(id)?;
        }
        for short in &self.shorts {
            claim(short.id.0)?;
            check_settings(&short.settings)?;
        }
        for track in self.all_tracks() {
            claim(track.id.0)?;
            check_subtitles(track)?;
            for (i, clip) in track.clips.iter().enumerate() {
                claim(clip.id.0)?;
                self.check_clip(clip, track)?;
                if i > 0 && track.clips[i - 1].end() > clip.start {
                    return Err(EditError::Overlap { clip: clip.id, with: track.clips[i - 1].id });
                }
            }
        }
        Ok(())
    }
}

fn check_subtitles(t: &Track) -> Result<(), EditError> {
    match &t.subtitles {
        Some(s) if t.kind != TrackKind::Video || !s.valid() => Err(EditError::InvalidTrack(t.id)),
        _ => Ok(()),
    }
}

fn check_settings(s: &Settings) -> Result<(), EditError> {
    let sample_rate_exact = s.sample_rate > 0 && super::time::FLICKS_PER_SECOND % i64::from(s.sample_rate) == 0;
    if s.width == 0 || s.height == 0 || !s.rate.is_exact() || !sample_rate_exact {
        return Err(EditError::BadSettings);
    }
    Ok(())
}

fn check_media(m: &Media) -> Result<(), EditError> {
    if m.duration <= Time::ZERO || !(m.has_video || m.has_audio) {
        return Err(EditError::BadMedia(m.id));
    }
    Ok(())
}

/// A named group of ops that is one step of undo.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Transaction {
    pub label: String,
    /// The timeline that is open when its ops start.
    #[serde(default)]
    pub on: Option<ShortId>,
    pub ops: Vec<Op>,
}

/// Applies `ops` starting on the timeline `on`, which the user may have left
/// since. Returns what takes them back, and the timeline that starts on.
fn run(project: &mut Project, on: Option<ShortId>, ops: Vec<Op>) -> Result<(Vec<Op>, Option<ShortId>), EditError> {
    let was = project.on;
    project.open(on)?;
    match project.apply_all(ops) {
        Ok(inverse) => Ok((inverse, project.on)),
        Err(e) => {
            project.open(was).expect("it was open before");
            Err(e)
        }
    }
}

/// Undo and redo stacks of transactions.
#[derive(Default)]
pub struct History {
    undo: Vec<Transaction>,
    redo: Vec<Transaction>,
}

impl History {
    pub fn apply(&mut self, project: &mut Project, tx: Transaction) -> Result<(), EditError> {
        let (inverse, on) = run(project, tx.on, tx.ops)?;
        self.undo.push(Transaction { label: tx.label, on, ops: inverse });
        self.redo.clear();
        Ok(())
    }

    /// Applies `ops` as part of the last transaction, so one undo takes back
    /// both: for edits that come in bursts, like typing. Only right for ops
    /// whose inverse in that transaction already restores what they change.
    pub fn amend_last(&mut self, project: &mut Project, ops: Vec<Op>) -> Result<(), EditError> {
        project.apply_all(ops)?;
        self.redo.clear();
        Ok(())
    }

    /// Undoes the last transaction; returns its label.
    pub fn undo(&mut self, project: &mut Project) -> Option<String> {
        let tx = self.undo.pop()?;
        let (redo, on) = run(project, tx.on, tx.ops).expect("an inverse transaction applies");
        self.redo.push(Transaction { label: tx.label.clone(), on, ops: redo });
        Some(tx.label)
    }

    pub fn redo(&mut self, project: &mut Project) -> Option<String> {
        let tx = self.redo.pop()?;
        let (undo, on) = run(project, tx.on, tx.ops).expect("a redo transaction applies");
        self.undo.push(Transaction { label: tx.label.clone(), on, ops: undo });
        Some(tx.label)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// What undo would undo.
    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|t| t.label.as_str())
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|t| t.label.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project_with_media() -> (Project, MediaId) {
        let mut p = Project::default();
        let id = MediaId(p.new_id());
        let media = Media { id, path: "/a.mp4".into(), duration: Time(1000), has_video: true, has_audio: true, still: false, aspect: None };
        p.apply(Op::AddMedia { media }).unwrap();
        (p, id)
    }

    fn clip(id: u64, media: MediaId, start: i64, source_in: i64, duration: i64) -> Clip {
        Clip { id: ClipId(id), media, start: Time(start), source_in: Time(source_in), duration: Time(duration), sound: true, level: Default::default(), placement: Default::default(), grade: Default::default(), cut_out: None, zooms: Vec::new(), mount: None, cursor: Default::default(), title: None, card: None, scene: None, enter: None, exit: None, speed: Default::default(), keys: Default::default(), spoken: None, cue: None }
    }

    #[test]
    fn a_failed_transaction_restores_everything() {
        let (mut p, m) = project_with_media();
        let before = p.clone();
        let track = Track::new(TrackId(100), TrackKind::Video, "V");
        let ops = vec![
            Op::AddTrack { index: 0, track },
            Op::AddClip { track: TrackId(100), clip: clip(101, m, 0, 0, 10) },
            // Overlaps the clip just added.
            Op::AddClip { track: TrackId(100), clip: clip(102, m, 5, 0, 10) },
        ];
        assert!(matches!(p.apply_all(ops), Err(EditError::Overlap { .. })));
        assert_eq!(p, before);
    }

    #[test]
    fn a_new_track_cannot_reuse_its_own_id_for_a_clip() {
        let (mut p, m) = project_with_media();
        let track = Track { clips: vec![clip(10, m, 0, 0, 5)], ..Track::new(TrackId(10), TrackKind::Video, "V") };
        assert_eq!(p.apply(Op::AddTrack { index: 0, track }), Err(EditError::DuplicateId(10)));
    }

    #[test]
    fn unrepresentable_times_and_ids_are_rejected() {
        let (mut p, m) = project_with_media();
        let t = TrackId(p.new_id());
        let track = Track::new(t, TrackKind::Video, "V");
        p.apply(Op::AddTrack { index: 0, track }).unwrap();
        let before = p.clone();
        for c in [
            clip(5, m, i64::MAX, 0, 1),
            clip(6, m, 0, i64::MAX, 1),
            clip(7, m, 0, 0, i64::MAX),
            clip(8, m, 0, -1, 5),
            clip(9, m, 0, 0, 0),
            clip(u64::MAX, m, 0, 0, 5),
            clip(0, m, 0, 0, 5),
        ] {
            assert!(p.apply(Op::AddClip { track: t, clip: c.clone() }).is_err(), "{c:?} accepted");
            assert_eq!(p, before);
        }
    }

    #[test]
    fn validate_catches_what_ops_would_reject() {
        let (p, m) = project_with_media();
        let mut bad = p.clone();
        bad.settings.height = 0;
        assert_eq!(bad.validate(), Err(EditError::BadSettings));
        let mut bad = p.clone();
        bad.settings.sample_rate = 47_999;
        assert_eq!(bad.validate(), Err(EditError::BadSettings));
        let mut bad = p.clone();
        bad.media.get_mut(&m).unwrap().duration = Time(0);
        assert_eq!(bad.validate(), Err(EditError::BadMedia(m)));
        let mut bad = p;
        let media = bad.media.get_mut(&m).unwrap();
        media.has_video = false;
        media.has_audio = false;
        assert_eq!(bad.validate(), Err(EditError::BadMedia(m)));
    }

    #[test]
    fn new_ids_are_unused_and_fit_in_a_javascript_number() {
        let p = Project::default();
        let ids: HashSet<u64> = (0..10_000).map(|_| p.new_id()).collect();
        assert_eq!(ids.len(), 10_000);
        assert!(ids.iter().all(|&id| id > 0 && id <= ID_MASK));
    }
}
