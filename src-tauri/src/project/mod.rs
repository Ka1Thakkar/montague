//! The edit itself: what media is used, where, and on which track. Rust owns
//! it; the preview, export and the agent's tools all read from it, and every
//! change is an [`Op`] with an inverse. Independent of Tauri, so it is tested
//! headless.

pub mod cursor;
pub mod beats;
pub mod card;
pub mod look;
pub mod changeset;
pub mod edit;
pub mod follow;
pub mod framing;
pub mod grade;
pub mod keys;
pub mod model;
pub mod recovery;
pub mod scene;
pub mod session;
pub mod speed;
pub mod store;
pub mod subtitles;
pub mod thumbnail;
pub mod time;
pub mod title;
pub mod transition;
pub mod zoom;

pub use model::{Clip, ClipId, CueClass, CueEntry, CueKey, CueKind, CueRef, Crop, CutOut, EditError, History, Level, Marker, MarkerId, Media, MediaId, Op, Placement, Project, ScriptDoc, ScriptId, Settings, Short, ShortId, Track, TrackId, TrackKind, Transaction};
pub use look::{CardLook, CardLookChange, CardStyle};
pub use beats::Beat;
pub use card::{Card, CardChange, Motion, OnScreen, Template};
pub use scene::{LayerChange, LayerKind, LayerProp, Paint, Posed, Scene, SceneChange, SceneLayer};
pub use grade::{Grade, GradeChange, Lut};
pub use keys::{Ease, Key, Keys, Prop};
pub use speed::Speed;
pub use subtitles::{SaidWord, Spoken, Stretch, Subtitles};
pub use time::{Rate, Time};
pub use title::{Align, Color, Title, TitleChange, TitleStyle};
pub use cursor::{Cursor, CursorChange};
pub use zoom::{Ground, Mount, MountChange, Zoom};
pub use transition::{Direction, Passage, Transition, TransitionKind};
