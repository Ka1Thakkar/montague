//! Montague's MCP server: the only way an agent touches the edit.
//!
//! Served over Streamable HTTP on 127.0.0.1, to the agents Montague spawns
//! and to agent apps the user connects. Every request needs a bearer token,
//! and the token says who is calling. Browsers are turned away (any request
//! with an `Origin` header), so a web page can't reach it.
//!
//! Reading is free. Every change an agent asks for goes into its open
//! changeset for the user to apply or reject in Montague; no tool applies
//! anything itself. Independent of Tauri: the app provides a [`Desk`].

use std::collections::HashMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use http_body_util::BodyExt;
use http_body_util::combinators::BoxBody;
use hyper::body::{Bytes, Incoming};
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig};
use rmcp::schemars::{self, JsonSchema};
use rmcp::transport::streamable_http_server::session::never::NeverSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{ErrorData, ServerHandler, tool, tool_handler, tool_router};
use serde::Deserialize;
use serde_json::json;
use tokio::net::TcpListener;

use crate::index::{Index, stills};
use crate::index::transcript::{Status as TranscriptStatus, Transcripts};
use crate::project::changeset::{Changeset, Intent, Mark, Part, named_clips};
use crate::project::framing::Framing;
use crate::project::edit::Edge;
use crate::project::grade::GradeChange;
use crate::project::{beats, subtitles};
use crate::project::session::{Animation, CropChange, Edit, NewKey, NewTransition, PlacementChange, Session, TITLE_SECS};
use crate::project::{
    Align, Paint, Scene, SceneChange, SceneLayer, ShortId, Card, CardChange, CardLookChange, CardStyle, ClipId, CueClass, CueEntry, CueKey, CueKind, CueRef, Direction, Ease, MediaId, Motion, Passage, Placement, Project, Prop, Template, TitleChange, TitleStyle, TrackId, TrackKind, TransitionKind,
};

/// What a call to [`Desk::with_session`] changed, so the app can tell the UI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Changed {
    Nothing,
    /// Proposals or changesets, not the project itself.
    Changesets,
}

/// Where the tools find the open project and what is known about its media.
pub trait Desk: Send + Sync + 'static {
    /// Runs `f` with the session locked, then tells whoever is watching
    /// about what it changed.
    fn with_session(&self, f: &mut dyn FnMut(&mut Session) -> Changed);
    fn index(&self) -> &Index;
    /// Transcripts of the media, when the app transcribes.
    fn transcripts(&self) -> Option<&Transcripts>;
}

/// Who is calling, from their token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Caller {
    /// Shown as the author of their changesets.
    pub name: String,
}

/// The tokens that may call, and who each one is.
#[derive(Default)]
pub struct Callers(Mutex<HashMap<String, Caller>>);

impl Callers {
    /// Lets `token` call as `name`.
    pub fn allow(&self, token: &str, name: &str) {
        self.lock().insert(token.into(), Caller { name: name.into() });
    }

    pub fn revoke(&self, token: &str) {
        self.lock().remove(token);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Caller>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn find(&self, token: &str) -> Option<Caller> {
        // Compare every token in full, so timing says nothing about them.
        let mut found = None;
        for (known, caller) in self.lock().iter() {
            let same = known.len() == token.len() && known.bytes().zip(token.bytes()).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0;
            if same {
                found = Some(caller.clone());
            }
        }
        found
    }
}

/// A random token, as hex.
pub fn new_token() -> std::io::Result<String> {
    use std::io::Read;
    let mut bytes = [0u8; 24];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// The running server.
pub struct Server {
    pub addr: SocketAddr,
    stop: tokio::sync::watch::Sender<bool>,
}

impl Server {
    pub fn url(&self) -> String {
        format!("http://{}/mcp", self.addr)
    }

    pub fn stop(&self) {
        let _ = self.stop.send(true);
    }
}

/// Serves the tools on 127.0.0.1:`port` (0 picks a free port).
pub async fn serve(desk: Arc<dyn Desk>, callers: Arc<Callers>, port: u16) -> std::io::Result<Server> {
    let listener = TcpListener::bind(("127.0.0.1", port)).await?;
    let addr = listener.local_addr()?;
    let config = StreamableHttpServerConfig::default()
        // Stateless: everything an agent leaves behind lives in the session.
        .with_legacy_session_mode(false)
        .with_json_response(true)
        .enforce_origin_validation()
        .with_sse_keep_alive(None);
    let service = Arc::new(StreamableHttpService::new(
        move || Ok(Tools::new(desk.clone())),
        Arc::new(NeverSessionManager::default()),
        config,
    ));
    let (stop, mut stopped) = tokio::sync::watch::channel(false);
    tokio::spawn(async move {
        loop {
            let (stream, _) = tokio::select! {
                accepted = listener.accept() => match accepted {
                    Ok(a) => a,
                    // Usually out of file descriptors: give some time back
                    // rather than spin.
                    Err(_) => {
                        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                        continue;
                    }
                },
                _ = stopped.changed() => return,
            };
            let (service, callers) = (service.clone(), callers.clone());
            tokio::spawn(async move {
                let handle = service_fn(move |request: Request<Incoming>| {
                    let (service, callers) = (service.clone(), callers.clone());
                    async move { Ok::<_, Infallible>(answer(&service, &callers, request).await) }
                });
                let _ = hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(stream), handle).await;
            });
        }
    });
    Ok(Server { addr, stop })
}

async fn answer(
    service: &StreamableHttpService<Tools, NeverSessionManager>,
    callers: &Callers,
    mut request: Request<Incoming>,
) -> Response<BoxBody<Bytes, Infallible>> {
    let token = request
        .headers()
        .get(hyper::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    let Some(caller) = token.and_then(|t| callers.find(t)) else {
        let body = http_body_util::Full::new(Bytes::from_static(b"Montague needs the token from its Connect an Agent screen.\n"));
        let mut response = Response::new(body.boxed());
        *response.status_mut() = StatusCode::UNAUTHORIZED;
        return response;
    };
    request.extensions_mut().insert(caller);
    service.handle(request).await
}

/// The tools, for one request.
#[derive(Clone)]
pub struct Tools {
    desk: Arc<dyn Desk>,
}

#[derive(Deserialize, JsonSchema)]
pub struct GetTimeline {
    /// The short it is on, from list_shorts, or 0 for the full video. When left
    /// out, the timeline the user has open, or had when you first changed it.
    short: Option<u64>,
}

#[derive(Deserialize, JsonSchema)]
pub struct ShortPart {
    /// The media file's id.
    media: u64,
    /// Seconds of the media file's own time, as get_transcript has them. They
    /// are moved to the ends of the words there.
    start: f64,
    end: f64,
}

#[derive(Deserialize, JsonSchema)]
pub struct MakeShort {
    /// What it is about, in a few words; its file is named after it.
    name: String,
    /// The parts of the full video it is made of, in the order they play. What
    /// was cut from the full video inside a part stays cut.
    parts: Vec<ShortPart>,
    /// Why it makes a good short, in a sentence the user reads when choosing.
    reason: String,
    /// Subtitles in large short lines, for watching without sound. Default
    /// true.
    subtitles: Option<bool>,
}

#[derive(Deserialize, JsonSchema)]
pub struct MakeThumbnail {
    /// What sets it apart, in a few words, such as "Shocked, close up".
    name: String,
    /// The file to take a frame of, and the frame's time in the file's own
    /// seconds.
    media: Option<u64>,
    at: Option<f64>,
    /// Instead, the id of a thumbnail in the project to start from a copy of.
    like: Option<u64>,
    /// Why it would make people click, in a sentence the user reads when
    /// choosing.
    reason: String,
}

#[derive(Deserialize, JsonSchema)]
pub struct PickFrame {
    clip: u64,
    /// Seconds of the file's own time.
    at: f64,
    label: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct RemoveShort {
    /// The short's id, from list_shorts.
    short: u64,
    label: Option<String>,
}

#[derive(Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum FramingParam {
    /// Covers the frame, which shows a part of the picture.
    Fill,
    /// Covers the frame, and the part shown goes with the speaker's face.
    Follow,
    /// All of the picture, over a blurred copy of itself.
    Whole,
}

#[derive(Deserialize, JsonSchema)]
pub struct SetFraming {
    /// Clips of footage; all of them on one timeline.
    clips: Vec<u64>,
    framing: FramingParam,
    /// For fill: the part of the picture to have in the middle, from 0, its
    /// left edge, to 1, its right. 0.5 when not given. It stops where the
    /// picture's edge meets the frame's.
    x: Option<f64>,
    /// The same down the picture, for footage taller than the frame.
    y: Option<f64>,
    label: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct FindShots {
    /// The media file's id, from get_timeline.
    media: u64,
}

#[derive(Deserialize, JsonSchema)]
pub struct GetFrames {
    /// Seconds: timeline time, or the media file's own time when media is
    /// given. At most 6.
    times: Vec<f64>,
    /// Look inside this media file instead of at the timeline.
    media: Option<u64>,
    /// The short it is on, from list_shorts, or 0 for the full video. When left
    /// out, the timeline the user has open, or had when you first changed it.
    short: Option<u64>,
    /// Width of each picture in pixels. Default 512, at most 1280.
    width: Option<u32>,
}

#[derive(Deserialize, JsonSchema)]
pub struct DescribeMedia {
    /// The media file's id.
    media: u64,
    /// Seconds of the media file's own time.
    start: f64,
    end: f64,
    /// What is on screen: people, places, objects, text, shot type, action.
    /// Plain words that someone might later search for.
    text: String,
}

#[derive(Deserialize, JsonSchema)]
pub struct GetDescriptions {
    /// The media file's id.
    media: u64,
    /// Only from here on, seconds of media time. Default the start.
    start: Option<f64>,
    /// Only before here. Default the end.
    end: Option<f64>,
}

#[derive(Deserialize, JsonSchema)]
pub struct SearchDescriptions {
    /// Words that must all appear, in any order. Case doesn't matter.
    words: String,
    /// Only this media file. Default all of the project's video.
    media: Option<u64>,
}

/// At most this many pictures per get_frames call.
const MAX_FRAMES: usize = 6;

#[derive(Deserialize, JsonSchema)]
pub struct FindSilences {
    /// The media file's id, from get_timeline.
    media: u64,
    /// Quieter than this counts as silence, in dBFS. Default -40; try -35
    /// for noisy rooms or -50 for very clean audio.
    threshold_db: Option<f32>,
    /// Shortest silence to report, seconds. Default 0.5.
    min_duration: Option<f64>,
    /// Room tone to keep next to the sound on each side, seconds. Default
    /// 0.1. Each reported silence is already shrunk by this much.
    padding: Option<f64>,
}

#[derive(Deserialize, JsonSchema)]
pub struct ReadScript {
    /// The script's id, from list_scripts. Default the first script.
    script: Option<u64>,
    /// Include every spoken word with its index (cues point at word indices). Default false.
    words: Option<bool>,
}

#[derive(Deserialize, JsonSchema)]
pub struct AlignScript {
    /// The script's id, from list_scripts. Default the first script.
    script: Option<u64>,
    /// Only these media files. Default every one with sound.
    media: Option<Vec<u64>>,
}

#[derive(Deserialize, JsonSchema, Clone, Copy)]
#[serde(rename_all = "camelCase")]
pub enum CueType {
    /// Already in the footage, such as "holding the Kindle". Check it with get_frames.
    Performance,
    /// Words on screen, possibly said at the same time.
    Text,
    /// A card from a template: a link, a name, an end card.
    Card,
    /// A map zoom, diagram or image composition.
    Illustration,
    /// A screen recording, screenshot or demo the user must supply.
    Screen,
    /// A beat, pause or "let it sit": changes timing, not what's seen.
    Pacing,
    /// A photo or clip the user must supply, such as "say hi to Satyarth".
    Asset,
}

#[derive(Deserialize, JsonSchema)]
pub struct CueChoice {
    /// The cue's number, from read_script.
    number: usize,
    #[serde(rename = "type")]
    kind: CueType,
    /// What will be done for it, in a few words the user will see, e.g. "Seen in A-cam at 0:42" or "Needs a recording from you".
    plan: String,
    /// For a pacing cue: the seconds of silence to keep there when assembling.
    hold: Option<f64>,
    /// For a screen or asset cue: how many seconds the shot runs, from the cue. Default 4.
    length: Option<f64>,
}

#[derive(Deserialize, JsonSchema)]
pub struct SetCues {
    /// The script's id, from list_scripts. Default the first script.
    script: Option<u64>,
    cues: Vec<CueChoice>,
}

#[derive(Deserialize, JsonSchema)]
pub struct FillShot {
    /// The placeholder's marker id, from get_shot_list or get_timeline.
    marker: u64,
    /// The media file to fill it with, from get_timeline.
    media: u64,
    /// Where in the file the shot starts, seconds of its own time. Default 0.
    from: Option<f64>,
    /// A few words for the user, e.g. "the library recording, from the first scroll".
    label: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct ShotList {
    /// The script's id, from list_scripts. Default the first script.
    script: Option<u64>,
}

#[derive(Deserialize, JsonSchema)]
pub struct Pick {
    /// The sentence's index, from align_script.
    sentence: usize,
    /// The chosen take's id, from align_script.
    take: String,
    /// Why this take, in a few words the user will see, e.g. "the only one without a stumble".
    reason: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct Assemble {
    /// The script's id, from list_scripts. Default the first script.
    script: Option<u64>,
    /// One chosen take per sentence to use, in any order; they're laid out in script order. Leave out sentences to skip.
    picks: Vec<Pick>,
    /// The longest silence to keep, in seconds: inside a take and between lines. Default 0.4.
    pause: Option<f64>,
}

#[derive(Deserialize, JsonSchema)]
pub struct GetTranscript {
    /// The media file's id, from get_timeline.
    media: u64,
    /// Only speech from here on, seconds of media time. Default the start.
    start: Option<f64>,
    /// Only speech before here, seconds of media time. Default the end.
    end: Option<f64>,
    /// Include each word's own times. Default false: segments only.
    words: Option<bool>,
}

#[derive(Deserialize, JsonSchema)]
pub struct SearchTranscript {
    /// Words to find, said in this order. Case and punctuation don't matter.
    phrase: String,
    /// Only this media file. Default all of the project's media.
    media: Option<u64>,
}

#[derive(Deserialize, JsonSchema)]
pub struct Range {
    /// Seconds.
    start: f64,
    /// Seconds.
    end: f64,
}

#[derive(Deserialize, JsonSchema)]
pub struct CutMedia {
    /// The media file's id.
    media: u64,
    /// Stretches of the media file's own time (seconds from its start, as
    /// find_silences reports them) to take out of the timeline wherever
    /// clips show them. The gaps close on every track.
    ranges: Vec<Range>,
    /// The short it is on, from list_shorts, or 0 for the full video. When left
    /// out, the timeline the user has open, or had when you first changed it.
    short: Option<u64>,
    /// A few words for the user's checklist, e.g. "Cut 14 silences".
    label: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct RestoreCut {
    /// The media file's id.
    media: u64,
    /// The stretch to bring back, in seconds of the media file's own time:
    /// a whole cut from get_timeline's `cuts`, or part of one.
    from: f64,
    to: f64,
    /// Where on the timeline (seconds) the cut is, when the same stretch
    /// was cut in more than one place.
    at: Option<f64>,
    /// The short it is on, from list_shorts, or 0 for the full video. When left
    /// out, the timeline the user has open, or had when you first changed it.
    short: Option<u64>,
    /// A few words for the user's checklist.
    label: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct Split {
    /// Timeline time, seconds.
    at: f64,
    /// Clip ids to split. Empty or left out splits every clip under `at`.
    clips: Option<Vec<u64>>,
    /// The short it is on, from list_shorts, or 0 for the full video. When left
    /// out, the timeline the user has open, or had when you first changed it.
    short: Option<u64>,
    label: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct DeleteClips {
    clips: Vec<u64>,
    /// Close the gap on every track, moving later clips up.
    ripple: bool,
    label: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum EdgeParam {
    Start,
    End,
}

#[derive(Deserialize, JsonSchema)]
pub struct TrimClip {
    clip: u64,
    /// Which end of the clip to move.
    edge: EdgeParam,
    /// Timeline time to move it to, seconds.
    to: f64,
    label: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct SlipClips {
    clips: Vec<u64>,
    /// Seconds: with 0.5 they show what comes half a second later in their
    /// media, and with -0.5 half a second earlier.
    by: f64,
    label: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct RollCut {
    /// The clip before the cut.
    clip: u64,
    /// Timeline time to move the cut to, seconds.
    to: f64,
    label: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct AddMarker {
    media: u64,
    /// When in the media's own time, seconds from the start of the file.
    at: f64,
    /// A few words to know it by.
    name: String,
    label: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct RemoveMarker {
    /// The marker's id, from get_timeline.
    marker: u64,
    label: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct MoveClips {
    clips: Vec<u64>,
    /// Seconds to move by; negative is earlier.
    by: f64,
    /// Track to move them onto, if another one.
    track: Option<u64>,
    label: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SetVolume {
    clips: Vec<u64>,
    /// Decibels: 0 is as recorded, -60 is silent, 24 is the loudest. Left as
    /// it is when not given.
    volume: Option<f64>,
    /// Seconds to fade in over at the clip's start; 0 for none.
    fade_in: Option<f64>,
    /// Seconds to fade out over at the clip's end; 0 for none.
    fade_out: Option<f64>,
    label: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SetPicture {
    clips: Vec<u64>,
    /// How far right of the frame's middle the picture's middle is, in frame
    /// widths: 0 is centred, 0.5 is on the right edge, negative is left.
    /// Anything not given stays as it is.
    x: Option<f64>,
    /// How far below the frame's middle, in frame heights; negative is up.
    y: Option<f64>,
    /// Size, where 1 just fits the whole picture inside the frame: 0.3 for a
    /// small picture in a corner, 1.2 to punch in.
    scale: Option<f64>,
    /// Degrees clockwise.
    rotation: Option<f64>,
    /// From 0, unseen, to 1, solid.
    opacity: Option<f64>,
    #[serde(default)]
    crop: CropParam,
    /// Go back to just filling the frame first.
    #[serde(default)]
    reset: bool,
    label: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CutOutClip {
    /// An image, or a clip that holds one frame of a video.
    clip: u64,
    /// `cut` takes away what is behind the subject. `front`, for a
    /// thumbnail, leaves the clip as it is and puts a cut-out copy of it in
    /// front of everything, so words over it are behind the subject. `undo`
    /// puts back what was cut away.
    how: CutOutParam,
    /// A line around the subject, as a part of the picture's height, up to
    /// 0.05: 0.01 stands out on a thumbnail, and 0 is none.
    outline: Option<f64>,
    /// The line's colour, such as #ffffff.
    outline_color: Option<String>,
    label: Option<String>,
}

#[derive(Clone, Copy, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum CutOutParam {
    Cut,
    Front,
    Undo,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SetColour {
    clips: Vec<u64>,
    /// Stops brighter, or negative for darker, from -5 to 5. Half a stop is
    /// already plain to see. Anything not given stays as it is.
    exposure: Option<f64>,
    /// This and the rest go from -1 to 1, where 0 is as shot. A tenth or two
    /// is usually enough.
    contrast: Option<f64>,
    /// The bright parts: negative brings back a bright sky or window.
    highlights: Option<f64>,
    /// The dark parts: positive lifts them.
    shadows: Option<f64>,
    /// Warmer (more orange), or negative for cooler (more blue).
    temperature: Option<f64>,
    /// More magenta, or negative for more green.
    tint: Option<f64>,
    /// -1 is black and white.
    saturation: Option<f64>,
    /// Put all of those back as shot first. A LUT the user chose stays.
    #[serde(default)]
    reset: bool,
    label: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Animate {
    clips: Vec<u64>,
    /// Each thing to change, with all of its keyframes: these replace any it
    /// has now.
    animations: Vec<AnimationParam>,
    label: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AnimationParam {
    /// In the units set_picture, set_colour and set_volume take: x, y, scale,
    /// rotation (which can go past a full turn), opacity, the crop's sides
    /// from 0 to 1, the colours, and gain in decibels.
    property: Prop,
    /// Two or more to change it from one to the next. None at all stops it
    /// changing.
    keyframes: Vec<KeyframeParam>,
}

#[derive(Deserialize, JsonSchema)]
pub struct KeyframeParam {
    /// Seconds from the clip's start, not the timeline's.
    at: f64,
    value: f64,
    /// How it goes from this one to the next: smooth sets off and arrives
    /// gently, and suits most things.
    #[serde(default)]
    ease: Ease,
}

/// How much to cut off each side, as a part of the picture's own width or
/// height from 0 to 1. What is left stays where it was, and sides not given
/// stay as they are.
#[derive(Default, Deserialize, JsonSchema)]
pub struct CropParam {
    left: Option<f64>,
    top: Option<f64>,
    right: Option<f64>,
    bottom: Option<f64>,
}

#[derive(Deserialize, JsonSchema)]
pub struct PlaceOnTop {
    media: u64,
    /// Timeline seconds where it starts.
    at: f64,
    /// Seconds into the file to start from; 0 when not given.
    from: Option<f64>,
    /// How many seconds it shows for. A video plays to its end when not
    /// given, and a still shows for 5 seconds.
    length: Option<f64>,
    /// The short it is on, from list_shorts, or 0 for the full video. When left
    /// out, the timeline the user has open, or had when you first changed it.
    short: Option<u64>,
    label: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MakeSubtitles {
    /// Make every line again from the transcripts, losing the changes made
    /// to them.
    #[serde(default)]
    start_again: bool,
    /// The short it is on, from list_shorts, or 0 for the full video. When left
    /// out, the timeline the user has open, or had when you first changed it.
    short: Option<u64>,
    label: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct ColourWords {
    on: bool,
    /// The short it is on, from list_shorts, or 0 for the full video. When left
    /// out, the timeline the user has open, or had when you first changed it.
    short: Option<u64>,
    label: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct GetSubtitles {
    /// The short it is on, from list_shorts, or 0 for the full video. When left
    /// out, the timeline the user has open, or had when you first changed it.
    short: Option<u64>,
    /// Timeline seconds to start and stop at; all of them when not given.
    from: Option<f64>,
    to: Option<f64>,
}

#[derive(Deserialize, JsonSchema)]
pub struct SubtitleText {
    /// From get_subtitles.
    id: u64,
    /// All it says now. A line break starts its second row; keep rows to
    /// about 42 characters, or 20 in vertical video.
    text: String,
}

#[derive(Deserialize, JsonSchema)]
pub struct FixSubtitles {
    lines: Vec<SubtitleText>,
    label: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct SplitSubtitle {
    id: u64,
    /// How many of its words stay in the first line.
    words: usize,
    label: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct JoinSubtitles {
    /// Lines that follow each other.
    ids: Vec<u64>,
    label: Option<String>,
}

#[derive(Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum StyleParam {
    /// Large words over the picture.
    Title,
    /// Words on a plain background that covers the picture.
    Card,
    /// A name, and who they are, low on the left.
    LowerThird,
    /// A line of text along the bottom.
    Caption,
}

#[derive(Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum AlignParam {
    Left,
    Center,
    Right,
}

/// How a title's words look. Anything not given stays as it is. Colours are
/// written #rrggbb, or #rrggbbaa to be see-through.
#[derive(Default, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct LookParam {
    /// A font family on the user's computer; empty for the system's own.
    /// Falls back to that when it isn't there.
    font: Option<String>,
    /// Height of the letters, as a part of the frame's shorter side: 0.1 is
    /// a large title and 0.045 a caption.
    size: Option<f64>,
    /// 100 to 900: 400 is regular and 700 bold.
    weight: Option<u16>,
    italic: Option<bool>,
    color: Option<String>,
    align: Option<AlignParam>,
    /// Distance between lines, in letter sizes.
    line_height: Option<f64>,
    /// How wide the text can be before it wraps, as a part of the frame's
    /// width.
    width: Option<f64>,
    /// Drawn behind the words; #00000000 for none.
    background: Option<String>,
    /// Whether the background covers the whole frame.
    fill: Option<bool>,
    /// The colour of a line around the letters.
    outline: Option<String>,
    /// In letter sizes, such as 0.05; 0 for none.
    outline_width: Option<f64>,
    /// A soft shadow behind the words, from 0, none, to 1.
    shadow: Option<f64>,
}

impl LookParam {
    fn change(self, text: Option<String>, detail: Option<String>) -> Result<TitleChange, String> {
        let color = |c: Option<String>| c.map(|c| c.parse()).transpose();
        Ok(TitleChange {
            text,
            detail,
            font: self.font,
            size: self.size,
            weight: self.weight,
            italic: self.italic,
            color: color(self.color)?,
            align: self.align.map(|a| match a {
                AlignParam::Left => Align::Left,
                AlignParam::Center => Align::Center,
                AlignParam::Right => Align::Right,
            }),
            line_height: self.line_height,
            width: self.width,
            background: color(self.background)?,
            fill: self.fill,
            outline: color(self.outline)?,
            outline_width: self.outline_width,
            shadow: self.shadow,
        })
    }
}

#[derive(Deserialize, JsonSchema)]
pub struct AddTitle {
    text: String,
    /// A smaller line below, such as what the person named does.
    detail: Option<String>,
    /// Timeline seconds where it starts.
    at: f64,
    /// How many seconds it shows for; 4 when not given.
    length: Option<f64>,
    /// What it starts out as; look then changes it.
    style: StyleParam,
    #[serde(default)]
    look: LookParam,
    /// How far right of the frame's middle its box's middle is, in frame
    /// widths; negative is left. The style's own place when not given.
    x: Option<f64>,
    /// How far below the frame's middle, in frame heights; negative is up.
    y: Option<f64>,
    /// The short it is on, from list_shorts, or 0 for the full video. When left
    /// out, the timeline the user has open, or had when you first changed it.
    short: Option<u64>,
    label: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct SetTitle {
    clips: Vec<u64>,
    text: Option<String>,
    /// The smaller line below; empty for none.
    detail: Option<String>,
    #[serde(default)]
    look: LookParam,
    label: Option<String>,
}

#[derive(Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum TemplateParam {
    Text,
    Name,
    Link,
    Callout,
    Quote,
    List,
    Photo,
}

impl TemplateParam {
    const ALL: [Self; 7] = [Self::Text, Self::Name, Self::Link, Self::Callout, Self::Quote, Self::List, Self::Photo];

    fn template(self) -> Template {
        match self {
            Self::Text => Template::Text,
            Self::Name => Template::Name,
            Self::Link => Template::Link,
            Self::Callout => Template::Callout,
            Self::Quote => Template::Quote,
            Self::List => Template::List,
            Self::Photo => Template::Photo,
        }
    }

    /// What it is for, what its text and its detail are, and what of it comes
    /// on as it is said.
    fn about(self) -> (&'static str, &'static str, Option<&'static str>, Option<&'static str>) {
        match self {
            Self::Text => ("Large words over the whole frame, hiding the picture: a line to land, a title, an end card.", "A few words. The second half is in the accent colour: what follows the first line break, or else half of the words.", None, Some("words")),
            Self::Name => ("Who is talking, low on the left over the picture.", "The name.", Some("What they do."), None),
            Self::Link => ("Where to go, low in the middle over the picture.", "The address, without https://; or without one to give, where to find it, such as Link in the description.", Some("A smaller line above it, such as Try it free."), None),
            Self::Callout => ("A ring round something in the picture, and what it is. The ring is in the middle of the frame: look with get_frames, then set_picture moves it to the thing and sizes it.", "What it is, in a few words.", None, None),
            Self::Quote => ("What someone said, on a panel, lighting up word by word.", "The words, without quotation marks.", Some("Who said it, without a dash."), Some("words")),
            Self::List => ("Points on a panel at the side, numbered, one coming on after the other.", "The points, one on each line, without numbers.", Some("A heading."), Some("points")),
            Self::Photo => ("A photo filling the frame, slowly growing.", "A caption; empty for none.", None, None),
        }
    }
}

#[derive(Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum MotionParam {
    Calm,
    /// Quicker, with a little bounce.
    Snappy,
    /// There all at once.
    None,
}

impl MotionParam {
    fn motion(self) -> Motion {
        match self {
            Self::Calm => Motion::Calm,
            Self::Snappy => Motion::Snappy,
            Self::None => Motion::None,
        }
    }
}

/// What brings on the words of a text or a quote, and the points of a list.
#[derive(Clone, Copy, Default, PartialEq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum TimingParam {
    /// Each comes on as it is said, wherever that is while the card is on
    /// screen. Those not said are spaced between the others.
    #[default]
    Speech,
    /// They follow each other at the card's own pace.
    Own,
}

#[derive(Deserialize, JsonSchema)]
pub struct AddCard {
    /// Which card; list_templates says what each is for.
    template: TemplateParam,
    text: String,
    /// The smaller line, for a template that has one.
    detail: Option<String>,
    /// The number of the script's cue it is for, from read_script. The card
    /// then starts where the cue falls in the cut, and the cue sheet shows
    /// the cue as made. Give it for every card a cue asks for, with `at` too
    /// when that is where the card should start instead.
    cue: Option<usize>,
    /// The script's id, for a cue. Default the first script.
    script: Option<u64>,
    /// Timeline seconds where it starts. Needed without a cue, or for one
    /// that isn't in the cut.
    at: Option<f64>,
    /// How many seconds it shows for. When not given, 4, or until just after
    /// the last of its parts is said.
    length: Option<f64>,
    motion: Option<MotionParam>,
    /// For a photo card: the media id of a still image, from get_timeline.
    picture: Option<u64>,
    #[serde(default)]
    timing: TimingParam,
    /// Timeline seconds at which each point of a list, or each word, comes
    /// on, one for every one, in order. For when what is said isn't what the
    /// card says, so it can't be matched.
    beats: Option<Vec<f64>>,
    /// The short it is on, from list_shorts, or 0 for the full video. When left
    /// out, the timeline the user has open, or had when you first changed it.
    short: Option<u64>,
    label: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct SetCard {
    clips: Vec<u64>,
    text: Option<String>,
    /// The smaller line; empty for none.
    detail: Option<String>,
    motion: Option<MotionParam>,
    /// The media id of a photo card's image; 0 takes it off.
    picture: Option<u64>,
    /// Matches one card's parts to what is said again, or stops them following
    /// it. Parts that stay the same keep their times when not given.
    timing: Option<TimingParam>,
    /// As for add_card, for one card.
    beats: Option<Vec<f64>>,
    label: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct AddScene {
    /// What it is, in a few words, for the timeline.
    name: String,
    /// What is drawn, the first at the back.
    layers: Vec<SceneLayer>,
    /// Covers the whole frame behind it, hiding the picture. Leave out to
    /// draw over the picture.
    backdrop: Option<Paint>,
    /// How many seconds it shows for.
    length: f64,
    /// The number of the script's cue it is for, from read_script. The scene
    /// then starts where the cue falls in the cut. Give it for every scene a
    /// cue asks for, with `at` too when that is where it should start instead.
    cue: Option<usize>,
    /// The script's id, for a cue. Default the first script.
    script: Option<u64>,
    /// Timeline seconds where it starts. Needed without a cue, or for one
    /// that isn't in the cut.
    at: Option<f64>,
    /// How it fades in and out as a whole; calm when not given.
    motion: Option<MotionParam>,
    /// The short it is on, from list_shorts, or 0 for the full video. When left
    /// out, the timeline the user has open, or had when you first changed it.
    short: Option<u64>,
    label: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct SetScene {
    /// The scene's clip id.
    clip: u64,
    name: Option<String>,
    /// Layers to draw anew, whole, each in place of the one with its name, or
    /// on top of the rest when there is none.
    #[serde(default)]
    put: Vec<SceneLayer>,
    /// Names of layers to take out. A group goes with all that is in it.
    #[serde(default)]
    remove: Vec<String>,
    backdrop: Option<Paint>,
    /// Takes the backdrop off, so the picture shows behind it.
    #[serde(default)]
    no_backdrop: bool,
    motion: Option<MotionParam>,
    label: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct GetScene {
    /// The scene's clip id.
    clip: u64,
}

#[derive(Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum CardStyleParam {
    /// Light words on a dark panel.
    Clean,
    /// Dark words on a light panel, in a font with serifs.
    Paper,
    /// Heavy dark words on a panel in the accent colour.
    Bold,
    /// Words straight on the picture.
    Plain,
}

#[derive(Deserialize, JsonSchema)]
pub struct SetLook {
    /// Only these cards, which then keep a look of their own. Leave out for
    /// the look all the project's cards share.
    #[serde(default)]
    clips: Vec<u64>,
    /// Has the clips look like the project's other cards again.
    #[serde(default)]
    shared: bool,
    /// Starts everything else over as the style has it, but for what is given
    /// with it.
    style: Option<CardStyleParam>,
    /// A font family on the user's computer; empty for the style's own.
    font: Option<String>,
    /// What stands out, and a bold card's panel, as #rrggbb.
    accent: Option<String>,
    /// The words, as #rrggbb.
    words: Option<String>,
    /// Behind the words, as #rrggbb, or #rrggbbaa to be see-through.
    panel: Option<String>,
    /// How round the panel's corners are, as a part of the frame's shorter
    /// side: 0 to 0.1.
    corner: Option<f64>,
    label: Option<String>,
}

#[derive(Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum TransitionParam {
    /// None: straight from one to the next.
    Cut,
    /// One picture fades into the other.
    Dissolve,
    /// Fades to a colour, then from it.
    Dip,
    /// An edge crosses the frame, with the new picture behind it.
    Wipe,
    /// The new picture pushes the old one out.
    Push,
}

#[derive(Clone, Copy, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum DirectionParam {
    #[default]
    Left,
    Right,
    Up,
    Down,
}

#[derive(Deserialize, JsonSchema)]
pub struct SetTransition {
    clips: Vec<u64>,
    /// Which end of the clips. Where two meet there is one transition
    /// between them, set from either side.
    edge: EdgeParam,
    kind: TransitionParam,
    /// Seconds; 0.5 when not given. It never takes more than half of a clip.
    length: Option<f64>,
    /// The way a wipe or push moves.
    #[serde(default)]
    direction: DirectionParam,
    /// What a dip fades through, as #rrggbb; black when not given.
    color: Option<String>,
    label: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SetSpeed {
    clips: Vec<u64>,
    /// Times normal speed, from 0.1 to 10: 2 is twice as fast. Stays as it
    /// is when not given.
    speed: Option<f64>,
    /// Whether to play backwards.
    reverse: Option<bool>,
    /// Leave what follows where it is, instead of moving it along as the
    /// clips get longer or shorter. A clip that would get longer then stops
    /// where the next one starts.
    #[serde(default)]
    keep_the_rest: bool,
    label: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct FreezeFrame {
    /// Timeline seconds of the frame to hold.
    at: f64,
    /// How many seconds to hold it; 2 when not given.
    length: Option<f64>,
    /// Whose frame; the topmost video there when not given.
    clip: Option<u64>,
    /// The short it is on, from list_shorts, or 0 for the full video. When left
    /// out, the timeline the user has open, or had when you first changed it.
    short: Option<u64>,
    label: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct SetTrack {
    track: u64,
    name: Option<String>,
    /// Silences the track.
    muted: Option<bool>,
    /// Hides a video track's picture.
    hidden: Option<bool>,
    /// Lowers the track's sound by this many decibels whenever other tracks
    /// are heard, and brings it back in their longer pauses: 12 suits music
    /// under speech. 0 turns it off; 40 is the most.
    duck: Option<f64>,
    label: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct NameChangeset {
    /// The short it is on, from list_shorts, or 0 for the full video. When left
    /// out, the timeline the user has open, or had when you first changed it.
    short: Option<u64>,
    /// What the changes are for, e.g. "Tighten the intro".
    title: String,
}

fn transition(p: &Passage) -> serde_json::Value {
    let t = &p.transition;
    json!({
        "kind": t.kind,
        "start": secs(p.from),
        "end": secs(p.to),
        "betweenClips": p.across,
        "direction": matches!(t.kind, TransitionKind::Wipe | TransitionKind::Push).then_some(t.direction),
        "color": (t.kind == TransitionKind::Dip).then_some(t.color),
    })
}

fn ok(value: serde_json::Value) -> Result<CallToolResult, ErrorData> {
    Ok(CallToolResult::structured(value))
}

fn refuse(message: impl Into<String>) -> Result<CallToolResult, ErrorData> {
    Ok(CallToolResult::error(vec![ContentBlock::text(message.into())]))
}

/// Seconds, to the microsecond.
fn secs(t: crate::project::Time) -> f64 {
    (t.as_secs_f64() * 1e6).round() / 1e6
}

/// How far past its start a card with no length given is listened for,
/// seconds, and how long it stays after the last of it is said.
const LISTEN_SECS: f64 = 20.0;
const AFTER_SAID_SECS: f64 = 2.0;

/// `result`, saying `more` as well, if it isn't an error.
fn with(mut result: CallToolResult, more: serde_json::Value) -> CallToolResult {
    if result.is_error == Some(true) {
        return result;
    }
    let mut value = result.structured_content.take().unwrap_or_else(|| json!({}));
    if let (Some(value), serde_json::Value::Object(more)) = (value.as_object_mut(), more) {
        value.extend(more);
    }
    CallToolResult::structured(value)
}

fn card_change(text: Option<String>, detail: Option<String>, motion: Option<MotionParam>, picture: Option<u64>) -> Result<CardChange, String> {
    if [&text, &detail].into_iter().flatten().any(|s| s.chars().count() > Card::LONGEST) {
        return Err(format!("a card's texts have at most {} characters each", Card::LONGEST));
    }
    Ok(CardChange { text, detail, motion: motion.map(MotionParam::motion), picture: picture.map(MediaId), beats: None })
}

/// Cue `number` of `script` (default the first), and where on the timeline it
/// falls, seconds, earliest first: nowhere when it isn't in the cut.
fn cue_place(project: &Project, script: Option<u64>, number: usize) -> Result<(CueKey, Vec<f64>), String> {
    let doc = match script {
        Some(id) => project.scripts.iter().find(|d| d.id.0 == id).ok_or_else(|| format!("no script {id}; list_scripts lists them"))?,
        None => project.scripts.first().ok_or("this project has no scripts yet")?,
    };
    let parsed = crate::script::parse(&doc.source);
    let i = parsed.cues.iter().position(|c| c.number == number).ok_or_else(|| format!("the script has no cue {number}; it has {}", parsed.cues.len()))?;
    // The words too: cues are renumbered as the script changes.
    let marks = project.markers.iter().filter(|m| m.cue == Some(CueRef { script: doc.id, number }) && m.label == parsed.cues[i].text);
    let mut at: Vec<_> = marks.flat_map(|m| project.marker_times(m)).collect();
    at.sort();
    Ok((cue_key(doc.id, &parsed, i), at.into_iter().map(secs).collect()))
}

/// Where something for a cue goes, or for no cue: `at` when given, or else
/// where the cue falls last: a cut is assembled after what was there, such as
/// the whole recording. Also the cue, and where else it falls.
fn place_for(project: &Project, script: Option<u64>, cue: Option<usize>, at: Option<f64>) -> Result<(Option<CueKey>, f64, Vec<f64>), String> {
    let (key, at, elsewhere) = match cue {
        Some(number) => {
            let (key, mut places) = cue_place(project, script, number)?;
            if let Some(made) = project.made_for(&key).next() {
                let (what, tool) = if made.scene.is_some() { ("scene", "set_scene") } else { ("card", "set_card") };
                return Err(format!("cue {number} already has a {what}, clip {}; change it with {tool}", made.id.0));
            }
            let at = at.or(places.last().copied()).ok_or_else(|| format!("cue {number} isn't in the cut; give `at`, the timeline seconds to start at"))?;
            places.retain(|t| *t != at);
            (Some(key), at, places)
        }
        None => (None, at.ok_or("say where it goes: a cue, or `at` in timeline seconds")?, Vec::new()),
    };
    if !at.is_finite() || at < 0.0 {
        return Err("times are timeline seconds, from 0".into());
    }
    Ok((key, at, elsewhere))
}

/// What to say of something added for no cue while there is a script: the cue
/// sheet still has its cue as not made, if it was for one.
fn for_no_cue(project: &Project, cue: Option<usize>) -> Option<&'static str> {
    (cue.is_none() && !project.scripts.is_empty())
        .then_some("made for no cue. If a cue of the script asks for it, delete this clip and add it again with both `cue` and `at`, or the cue counts as not made")
}

/// The longest YouTube takes as a short, seconds.
const LONGEST_SHORT: f64 = 180.0;
/// What is kept around the words of a short's part, seconds, where nothing
/// else is said.
const BEFORE_WORDS: f64 = 0.1;
const AFTER_WORDS: f64 = 0.3;
/// A silence this long, seconds, ends a sentence whatever is written.
const BREATH: f64 = 0.8;

/// A part of a file's speech.
struct WholeWords {
    from: f64,
    to: f64,
    /// What of the same sentence is said just before it, and after.
    before: Option<String>,
    after: Option<String>,
}

/// The words of `words` that are mostly from `from` to `to`, whole; or that
/// stretch as it is when nothing is said in it.
fn whole_words(words: &[&crate::index::transcript::Word], from: f64, to: f64) -> WholeWords {
    let inside = |w: &&crate::index::transcript::Word| (from..=to).contains(&((w.start + w.end) / 2.0));
    let (Some(first), Some(last)) = (words.iter().position(inside), words.iter().rposition(inside)) else {
        return WholeWords { from, to, before: None, after: None };
    };
    let said = |range: std::ops::Range<usize>| words[range].iter().map(|w| w.text.trim()).collect::<Vec<_>>().join(" ");
    // Whether a sentence ends with word `i`.
    let ends = |i: usize| {
        let written = words[i].text.trim().trim_end_matches(['"', '”', '’', '\'', ')', '*']).ends_with(['.', '!', '?', '…', '。', '！', '？', '।']);
        written || words.get(i + 1).is_none_or(|next| next.start - words[i].end > BREATH)
    };
    let (before, after) = (first.checked_sub(1), words.get(last + 1));
    WholeWords {
        from: (words[first].start - BEFORE_WORDS).max(before.map_or(0.0, |i| words[i].end)).min(words[first].start),
        to: (words[last].end + AFTER_WORDS).min(after.map_or(f64::MAX, |w| w.start)).max(words[last].end),
        before: before.filter(|&i| !ends(i)).map(|i| said((i.saturating_sub(5)..i).rfind(|&j| ends(j)).map_or(i.saturating_sub(5), |j| j + 1)..i + 1)),
        after: (!ends(last)).then(|| said(last + 1..(last + 1..last + 7).find(|&j| j >= words.len() || ends(j)).map_or(last + 7, |j| j + 1).min(words.len()))),
    }
}

/// Whether `clip` is on screen while `project` plays `part`.
fn shows_with(project: &Project, clip: &crate::project::Clip, part: &Part) -> bool {
    let plays = |c: &&crate::project::Clip| c.media == part.media && !c.is_drawn() && c.source_in.as_secs_f64() < part.to && c.source_out().as_secs_f64() > part.from;
    project.tracks.iter().flat_map(|t| &t.clips).filter(plays).any(|c| {
        let at = |media: f64| c.start.as_secs_f64() + (media - c.source_in.as_secs_f64()) / c.speed.factor().abs().max(1e-3);
        let (from, to) = (at(part.from).max(c.start.as_secs_f64()), at(part.to).min(c.end().as_secs_f64()));
        clip.start.as_secs_f64() < to && clip.end().as_secs_f64() > from
    })
}

fn caller(context: &rmcp::service::RequestContext<rmcp::RoleServer>) -> Caller {
    context
        .extensions
        .get::<http::request::Parts>()
        .and_then(|p| p.extensions.get::<Caller>())
        .cloned()
        .unwrap_or_else(|| Caller { name: "Agent".into() })
}

/// Which timeline a call is for.
#[derive(Clone, Debug, Default)]
enum Where {
    /// The one the caller has been changing, or else the one open.
    #[default]
    Usual,
    Full,
    Short(u64),
    /// The one with these clips or tracks.
    Of(Vec<u64>),
}

impl Where {
    /// As a tool's `short` says.
    fn short(short: Option<u64>) -> Self {
        match short {
            None => Self::Usual,
            Some(0) => Self::Full,
            Some(id) => Self::Short(id),
        }
    }

    /// Where `edit` goes: with the clips or the track it names, or else as
    /// `short` says.
    fn of(edit: &Edit, short: Option<u64>) -> Self {
        let named = match edit {
            Edit::SetTrack { track, .. } => vec![track.0],
            edit => named_clips(edit).iter().map(|c| c.0).collect(),
        };
        if named.is_empty() { Self::short(short) } else { Self::Of(named) }
    }
}

/// A timeline, and the caller's open changeset for it, if there is one.
#[derive(Clone, Copy, Debug)]
struct Place {
    on: Option<ShortId>,
    changeset: Option<u64>,
}

/// The timeline a changeset's next proposal is for.
fn leads_to(session: &Session, c: &Changeset) -> Option<ShortId> {
    session.staged(c.id).ok().and_then(|p| p.on)
}

fn find_place(session: &Session, caller: &Caller, at: &Where) -> Result<Place, String> {
    let mine = || session.changesets().iter().rev().filter(|c| c.author == caller.name);
    let on = |on: Option<ShortId>| {
        // One whose short can't be made any more leads nowhere.
        let leads = |c: &&Changeset| if c.makes_short() { on.is_some() && leads_to(session, c) == on } else { c.on == on };
        Place { on, changeset: mine().find(leads).map(|c| c.id) }
    };
    let usual = || match mine().find(|c| !c.makes_short()) {
        Some(c) => Place { on: c.on, changeset: Some(c.id) },
        None => Place { on: session.project().on, changeset: None },
    };
    match at {
        Where::Usual => Ok(usual()),
        Where::Full => Ok(on(None)),
        Where::Short(id) => {
            let place = on(Some(ShortId(*id)));
            let there = place.changeset.is_some() || session.project().short(ShortId(*id)).is_some();
            there.then_some(place).ok_or_else(|| format!("no short {id}; list_shorts lists them"))
        }
        Where::Of(ids) => {
            let has = |place: &Place| seen(session, *place).is_some_and(|p| ids.iter().any(|&id| p.clip(ClipId(id)).is_some() || p.track(TrackId(id)).is_some()));
            let made = mine().filter(|c| c.makes_short()).filter_map(|c| leads_to(session, c));
            let shorts = session.project().shorts.iter().map(|s| s.id);
            let places = std::iter::once(usual()).chain(made.chain(shorts).map(|id| on(Some(id)))).chain([on(None)]);
            // With none, the usual one says they are gone.
            Ok(places.into_iter().find(has).unwrap_or_else(usual))
        }
    }
}

/// The project as the caller sees it there: with their proposals applied.
fn seen(session: &Session, place: Place) -> Option<Project> {
    if let Some(id) = place.changeset {
        return session.staged(id).ok().cloned();
    }
    let mut project = session.project().clone();
    project.open(place.on).ok()?;
    Some(project)
}

/// As [`seen`], where the caller usually is.
fn seen_usually(session: &Session, caller: &Caller) -> Project {
    find_place(session, caller, &Where::Usual).ok().and_then(|place| seen(session, place)).unwrap_or_else(|| session.project().clone())
}

/// What a timeline is called.
fn timeline_name(project: &Project) -> &str {
    project.on.and_then(|id| project.short(id)).map_or("the full video", |s| &s.name)
}

/// The key of cue `i` of a parsed script.
fn cue_key(script: crate::project::ScriptId, parsed: &crate::script::Script, i: usize) -> CueKey {
    CueKey { script, text: parsed.cues[i].text.clone(), occurrence: crate::script::occurrence(&parsed.cues, i) }
}

fn kind_name(kind: CueKind) -> &'static str {
    match kind {
        CueKind::Performance => "performance",
        CueKind::Text => "text",
        CueKind::Card => "card",
        CueKind::Illustration => "illustration",
        CueKind::Screen => "screen",
        CueKind::Pacing => "pacing",
        CueKind::Asset => "asset",
    }
}

/// A script's screen and asset cues: what to record, and their
/// placeholders on the timeline.
fn shot_list(project: &Project, doc: &crate::project::ScriptDoc) -> Vec<serde_json::Value> {
    let parsed = crate::script::parse(&doc.source);
    (0..parsed.cues.len())
        .filter_map(|i| {
            let cue = &parsed.cues[i];
            let class = project.cue_class(&cue_key(doc.id, &parsed, i))?;
            if !matches!(class.kind, CueKind::Screen | CueKind::Asset) {
                return None;
            }
            let slots: Vec<_> = project
                .markers
                .iter()
                .filter(|m| m.length.is_some() && m.cue == Some(CueRef { script: doc.id, number: cue.number }))
                .map(|m| json!({
                    "marker": m.id.0,
                    "timeline": project.marker_times(m).first().map(|t| secs(*t)),
                    "filled": project.filled(m),
                }))
                .collect();
            Some(json!({
                "cue": cue.number,
                "text": cue.text,
                "type": kind_name(class.kind),
                "plan": class.plan,
                "length": class.length,
                "placeholders": slots,
            }))
        })
        .collect()
}

/// The names of Montague's tools, as agents see them.
pub fn tool_names() -> Vec<String> {
    Tools::tool_router().list_all().into_iter().map(|t| t.name.to_string()).collect()
}

/// A take's id for tools: its media and media-time start, as "m3@12.400".
fn take_id(media: u64, start: f64) -> String {
    format!("m{media}@{start:.3}")
}

/// The media and start of a take id made by [`take_id`].
fn parse_take_id(id: &str) -> Option<(u64, f64)> {
    let (media, start) = id.strip_prefix('m')?.split_once('@')?;
    Some((media.parse().ok()?, start.parse().ok()?))
}

/// "1:05.2" for 65.2 seconds of media time.
fn clock(secs: f64) -> String {
    let tenths = (secs * 10.0).round() as u64;
    format!("{}:{:02}.{}", tenths / 600, tenths / 10 % 60, tenths % 10)
}

/// A script as an agent reads it: what's spoken in each section, and where
/// each cue and note sits among the spoken words.
fn describe_script(doc: &crate::project::ScriptDoc, with_words: bool, project: &Project) -> serde_json::Value {
    let script = crate::script::parse(&doc.source);
    let spoken = |range: std::ops::Range<usize>| script.words[range].iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
    // The few words before a place, so it can be found in a transcript.
    let lead_in = |after: Option<usize>| after.map(|i| spoken(i.saturating_sub(5)..i + 1));
    json!({
        "id": doc.id.0,
        "name": doc.name,
        "title": script.title.as_ref().map(|t| &t.text),
        "preamble": script.preamble.as_ref().map(|t| &t.text),
        "wordCount": script.words.len(),
        "sections": script.sections.iter().enumerate().map(|(i, s)| json!({
            "index": i,
            "heading": s.heading.as_ref().map(|h| &h.text),
            "words": [s.words.start, s.words.end],
            "spoken": spoken(s.words.clone()),
        })).collect::<Vec<_>>(),
        "cues": script.cues.iter().enumerate().map(|(i, c)| {
            let key = cue_key(doc.id, &script, i);
            let class = project.cue_class(&key);
            json!({
                "number": c.number,
                "text": c.text,
                "section": c.section,
                "afterWord": c.after_word,
                "beforeWord": c.before_word,
                "after": lead_in(c.after_word),
                "type": class.map(|k| kind_name(k.kind)),
                "plan": class.map(|k| &k.plan),
                "hold": class.and_then(|k| k.hold),
                "cards": project.made_for(&key).map(|c| c.id.0).collect::<Vec<_>>(),
            })
        }).collect::<Vec<_>>(),
        "notes": script.notes.iter().map(|n| json!({
            "text": n.text,
            "section": n.section,
            "afterWord": n.after_word,
            "after": lead_in(n.after_word),
        })).collect::<Vec<_>>(),
        "warnings": script.warnings.iter().map(|w| &w.message).collect::<Vec<_>>(),
        "spokenWords": with_words.then(|| script.words.iter().map(|w| &w.text).collect::<Vec<_>>()),
    })
}

/// The number the cue `key` has in its script now, if it is still there.
fn cue_number(project: &Project, key: &CueKey) -> Option<usize> {
    let parsed = crate::script::parse(&project.script(key.script)?.source);
    (0..parsed.cues.len()).find(|&i| cue_key(key.script, &parsed, i) == *key).map(|i| parsed.cues[i].number)
}

/// What may be wrong with `scene`: layers that go on changing after it is
/// over, and text over the frame's edges once everything has come on.
fn scene_notes(project: &Project, scene: &Scene, length: f64) -> serde_json::Value {
    let late = |l: &&SceneLayer| l.keys.values().flatten().any(|k| k.at > length);
    let late: Vec<&str> = scene.layers.iter().filter(late).map(|l| l.name.as_str()).collect();
    let laid = crate::preview::scenes::lay_out(scene, &project.look, &Default::default(), (project.settings.width, project.settings.height));
    json!({ "changesAfterItEnds": late, "textOverTheEdge": laid.cut_off(length) })
}

/// A card as an agent reads it: with when its parts come on, on the timeline.
fn describe_card(project: &Project, track: &crate::project::Track, clip: &crate::project::Clip, card: &Card) -> serde_json::Value {
    let mut value = json!(Card { beats: Vec::new(), ..card.clone() });
    if !card.beats.is_empty() {
        let start = track.card_run(clip).map_or(clip.start, |run| track.clips[*run.start()].start).as_secs_f64();
        let beats: Vec<_> = project.beat_times(track, clip).into_iter().map(|b| b.map(|b| ((start + b) * 1e3).round() / 1e3)).collect();
        value["beats"] = json!(beats);
    }
    value
}

fn keyframes(clip: &crate::project::Clip) -> serde_json::Value {
    let of = |keys: &[crate::project::Key]| keys.iter().map(|k| json!({ "at": secs(k.at), "value": k.value, "ease": k.ease })).collect::<Vec<_>>();
    clip.keys.iter().map(|(prop, keys)| json!({ "property": prop, "keyframes": of(keys) })).collect()
}

/// `value` without what is null: with a lot of clips, that is much of it.
fn given(mut value: serde_json::Value) -> serde_json::Value {
    if let Some(fields) = value.as_object_mut() {
        fields.retain(|_, v| !v.is_null());
    }
    value
}

fn describe(project: &Project) -> serde_json::Value {
    let fps = f64::from(project.settings.rate.num) / f64::from(project.settings.rate.den);
    let mut media: Vec<_> = project.media.values().collect();
    media.sort_by_key(|m| m.path.clone());
    json!({
        "settings": { "width": project.settings.width, "height": project.settings.height, "fps": fps, "cardLook": project.look },
        "duration": secs(project.duration()),
        "media": media.iter().map(|m| json!({
            "id": m.id.0,
            "name": m.path.file_name().map(|n| n.to_string_lossy().into_owned()),
            "duration": secs(m.duration),
            "hasVideo": m.has_video,
            "hasAudio": m.has_audio,
            "still": m.still,
            "aspect": m.aspect,
        })).collect::<Vec<_>>(),
        "markers": project.markers.iter().map(|m| json!({
            "id": m.id.0,
            "label": m.label,
            "cue": m.cue.map(|c| json!({ "script": c.script.0, "number": c.number })),
            "media": m.media.0,
            "at": secs(m.at),
            "timeline": project.marker_times(m).into_iter().map(secs).collect::<Vec<_>>(),
            "placeholder": m.length.map(|l| json!({ "length": secs(l), "filled": project.filled(m) })),
        })).collect::<Vec<_>>(),
        "cuts": crate::project::edit::cuts(project).iter().map(|c| json!({
            "track": c.track.0,
            "timeline": secs(c.at),
            "media": c.media.0,
            "from": secs(c.from),
            "to": secs(c.to),
        })).collect::<Vec<_>>(),
        "tracks": project.tracks.iter().map(|t| json!({
            "id": t.id.0,
            "kind": match t.kind { TrackKind::Video => "video", TrackKind::Audio => "audio" },
            "name": t.name,
            "muted": t.muted,
            "hidden": t.hidden,
            "locked": t.locked,
            "duck": t.duck,
            // Many, and all alike: get_subtitles lists them.
            "subtitles": t.subtitles.as_ref().map(|s| json!({ "lines": t.clips.len(), "look": s.title, "picture": s.placement, "colourWords": s.colour_words })),
            "clips": t.clips.iter().enumerate().filter(|_| t.subtitles.is_none()).map(|(i, c)| given(json!({
                "id": c.id.0,
                "media": (!c.is_drawn()).then_some(c.media.0),
                "title": c.title,
                "card": c.card.as_ref().map(|card| describe_card(project, t, c, card)),
                // All of it is a lot: get_scene has it.
                "scene": c.scene.as_ref().map(|s| json!({ "name": s.name, "layers": s.layers.iter().map(|l| &l.name).collect::<Vec<_>>() })),
                "cue": c.cue.as_ref().and_then(|key| cue_number(project, key)).map(|number| json!({ "script": c.cue.as_ref().map(|k| k.script.0), "number": number })),
                "start": secs(c.start),
                "end": secs(c.end()),
                "sourceIn": secs(c.source_in),
                "sourceOut": secs(c.source_out()),
                "speed": c.speed.factor(),
                "sound": c.sound,
                "volume": c.level.gain,
                "fadeIn": secs(c.level.fade_in),
                "fadeOut": secs(c.level.fade_out),
                "picture": (t.kind == TrackKind::Video && c.placement != Placement::default()).then_some(c.placement),
                "colour": (t.kind == TrackKind::Video && !c.grade.is_neutral()).then_some(&c.grade),
                "cutOut": project.cut_out(c),
                "keyframes": (!c.keys.is_empty()).then(|| keyframes(c)),
                "transitionIn": t.entering(i).as_ref().map(transition),
                "transitionOut": t.leaving(i).as_ref().map(transition),
            }))).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    })
}

impl Tools {
    pub fn new(desk: Arc<dyn Desk>) -> Self {
        Self { desk }
    }

    /// Adds a proposal to the caller's open changeset for that timeline,
    /// opening one if needed.
    fn propose(&self, caller: &Caller, at: &Where, label: String, intent: Intent) -> Result<CallToolResult, ErrorData> {
        let mut result = None;
        self.desk.with_session(&mut |session| {
            let place = match find_place(session, caller, at) {
                Ok(place) => place,
                Err(why) => {
                    result = Some(refuse(why));
                    return Changed::Nothing;
                }
            };
            let opened = place.changeset.is_none();
            let id = match place.changeset.map_or_else(|| session.open_changeset_on(place.on, &format!("Changes from {}", caller.name), &caller.name), Ok) {
                Ok(id) => id,
                Err(e) => {
                    result = Some(refuse(e.to_string()));
                    return Changed::Nothing;
                }
            };
            match session.propose(id, &label, intent.clone()) {
                Ok(proposal) => {
                    result = Some(ok(json!({
                        "changeset": id,
                        "proposal": proposal,
                        "timeline": session.staged(id).map(timeline_name).unwrap_or_default(),
                        "note": "Proposed. The user reviews and applies changesets in Montague; call get_timeline to see the timeline as it would be.",
                    })));
                    Changed::Changesets
                }
                Err(e) => {
                    if opened {
                        let _ = session.reject_changeset(id);
                    }
                    result = Some(refuse(e.to_string()));
                    Changed::Nothing
                }
            }
        });
        result.expect("with_session runs its closure")
    }

    /// The project as it would be with the caller's changes there applied.
    fn staged(&self, context: &rmcp::service::RequestContext<rmcp::RoleServer>, at: &Where) -> Result<Project, String> {
        let caller = caller(context);
        let mut project = Err(String::new());
        self.desk.with_session(&mut |session| {
            project = find_place(session, &caller, at).and_then(|place| seen(session, place).ok_or_else(|| "that short is gone".into()));
            Changed::Nothing
        });
        project
    }

    /// What is heard in `project`, asked for one by one, so that those never
    /// asked for are; and why the others aren't there.
    fn heard_in(&self, project: &Project) -> (subtitles::Transcripts, Vec<String>) {
        let mut found = subtitles::Transcripts::new();
        let mut pending = Vec::new();
        for id in subtitles::media_heard(project) {
            let Some(m) = project.media.get(&id) else { continue };
            match self.transcript(&m.path) {
                Ok(t) => {
                    found.insert(id, t);
                }
                Err(why) => pending.push(format!("{}: {why}", m.path.file_name().unwrap_or(m.path.as_os_str()).to_string_lossy())),
            }
        }
        (found, pending)
    }

    /// The beats of `card` as asked for, on screen from `from` to `to`: at the
    /// times given, or else as its parts are said. Also when the last of it is
    /// said, and what to tell the agent.
    fn beats(&self, project: &Project, card: &Card, timing: TimingParam, given: Option<&[f64]>, from: f64, to: f64) -> Result<(beats::Said, serde_json::Value), String> {
        let parts = card.parts();
        if let Some(given) = given {
            if given.len() != parts.len() {
                return Err(format!("the card has {} parts that come on by themselves, and {} beats were given", parts.len(), given.len()));
            }
            if !given.is_sorted() || given.iter().any(|t| !t.is_finite() || *t < 0.0) {
                return Err("beats are timeline seconds, each no earlier than the one before".into());
            }
            let beat = |&t: &f64| project.beat_at(t).map(Some).ok_or_else(|| format!("no footage plays at {t} for a beat to be in"));
            let found = given.iter().map(beat).collect::<Result<Vec<_>, _>>()?;
            return Ok((beats::Said { beats: found, until: given.last().copied().unwrap_or(from) }, json!("as given")));
        }
        if timing == TimingParam::Own || parts.is_empty() {
            return Ok((beats::Said { until: from, ..Default::default() }, json!("at its own pace")));
        }
        let (transcripts, pending) = self.heard_in(project);
        let said = beats::listen(project, &transcripts, card, from, to);
        let missing: Vec<&str> = parts.iter().enumerate().filter(|(i, _)| !matches!(said.beats.get(*i), Some(Some(_)))).map(|(_, p)| *p).collect();
        let note = if missing.len() < parts.len() {
            json!({ "asSaid": parts.len() - missing.len(), "notHeard": missing })
        } else if pending.is_empty() {
            json!("at its own pace: none of it is said while it is on screen")
        } else {
            json!(format!("at its own pace: what is said isn't transcribed. {}", pending.join("; ")))
        };
        Ok((said, note))
    }

    /// The clip that is there now and wasn't in `before`, for one just added.
    fn added(&self, context: &rmcp::service::RequestContext<rmcp::RoleServer>, at: &Where, before: &Project) -> Option<u64> {
        let now = self.staged(context, at).ok()?;
        now.tracks.iter().flat_map(|t| &t.clips).find(|c| before.clip(c.id).is_none()).map(|c| c.id.0)
    }

    /// `short` as the tool was given it, for an edit that names no clips.
    fn propose_edit(&self, context: &rmcp::service::RequestContext<rmcp::RoleServer>, short: Option<u64>, label: Option<String>, default: &str, edit: Edit) -> Result<CallToolResult, ErrorData> {
        self.propose(&caller(context), &Where::of(&edit, short), label.unwrap_or_else(|| default.into()), Intent::Edit { edit })
    }
}

/// A script lined up with the transcripts of the project's media.
struct Aligned {
    doc: crate::project::ScriptDoc,
    script: crate::script::Script,
    sentences: Vec<std::ops::Range<usize>>,
    /// Each sentence's takes.
    takes: Vec<Vec<crate::align::Take>>,
    /// What was heard in each transcribed media file.
    heard: Vec<(u64, Vec<crate::index::transcript::Word>)>,
    /// Media not transcribed yet, and why.
    pending: Vec<serde_json::Value>,
}

impl Tools {
    /// Lines up `script` (default the first) with the media in `only`
    /// (default all with sound).
    fn aligned(&self, script: Option<u64>, only: Option<&[u64]>) -> Result<Aligned, String> {
        let mut doc = None;
        let mut media: Vec<(u64, std::path::PathBuf)> = Vec::new();
        self.desk.with_session(&mut |session| {
            let project = session.project();
            doc = match script {
                Some(id) => project.scripts.iter().find(|d| d.id.0 == id),
                None => project.scripts.first(),
            }
            .cloned();
            media = project
                .media
                .values()
                .filter(|m| m.has_audio && only.is_none_or(|ids| ids.contains(&m.id.0)))
                .map(|m| (m.id.0, m.path.clone()))
                .collect();
            Changed::Nothing
        });
        let Some(doc) = doc else {
            return Err(match script {
                Some(id) => format!("no script {id}; list_scripts lists them"),
                None => "this project has no scripts yet".into(),
            });
        };
        if media.is_empty() {
            return Err("there's no footage with sound to line the script up with; import some first".into());
        }
        let mut heard = Vec::new();
        let mut pending = Vec::new();
        for (id, path) in &media {
            match self.transcript(path) {
                Ok(t) => heard.push((*id, t.words().cloned().collect::<Vec<_>>())),
                Err(why) => pending.push(json!({ "media": id, "why": why })),
            }
        }
        let script = crate::script::parse(&doc.source);
        let words: Vec<String> = script.words.iter().map(|w| w.text.clone()).collect();
        let sentences = crate::align::sentences(&script.words);
        let lists: Vec<(u64, &[crate::index::transcript::Word])> = heard.iter().map(|(id, w)| (*id, w.as_slice())).collect();
        let takes = crate::align::align(&words, &sentences, &lists);
        Ok(Aligned { doc, script, sentences, takes, heard, pending })
    }

    fn media_path(&self, media: u64) -> Option<std::path::PathBuf> {
        let mut path = None;
        self.desk.with_session(&mut |session| {
            path = session.project().media.get(&MediaId(media)).map(|m| m.path.clone());
            Changed::Nothing
        });
        path
    }

    /// `path`'s transcript, or why there isn't one (asking for it if it
    /// hasn't been yet).
    fn transcript(&self, path: &std::path::Path) -> Result<Arc<crate::index::transcript::Transcript>, String> {
        let Some(transcripts) = self.desk.transcripts() else { return Err("transcription isn't available here".into()) };
        if let Some(t) = transcripts.get(path) {
            return Ok(t);
        }
        // Ask for it only if it was never asked for: asking again would
        // queue a failed file afresh and hide why it failed.
        if transcripts.status(path).is_none() {
            transcripts.request(path);
        }
        Err(match transcripts.status(path) {
            Some(TranscriptStatus::NeedsModel) => {
                "no speech model is downloaded yet; ask the user to choose one in Montague's Speech settings".into()
            }
            Some(TranscriptStatus::NoSound) => "that file has no sound".into(),
            Some(TranscriptStatus::Failed { error }) => format!("transcribing failed: {error}"),
            Some(TranscriptStatus::Working { fraction }) => {
                format!("still transcribing ({}% done); try again shortly", (fraction * 100.0).floor())
            }
            _ => "queued for transcription; try again shortly".into(),
        })
    }
}

#[tool_router]
impl Tools {
    #[tool(description = "A timeline as it would be with your proposed changes applied. A project has one for the full video and one for each short made from it: `short` says which, and without it this is the one the user has open, or had when you made your first change. Settings, media files (ids, names, durations) and tracks with their clips. Times are seconds; a clip shows its media from sourceIn to sourceOut, placed from start to end on the timeline, at speed times normal (negative plays from sourceOut back to sourceIn). Also lists your open changeset for it.")]
    fn get_timeline(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<GetTimeline>) -> Result<CallToolResult, ErrorData> {
        let caller = caller(&context);
        let mut result = None;
        self.desk.with_session(&mut |session| {
            let found = find_place(session, &caller, &Where::short(p.short)).and_then(|place| Ok((place, seen(session, place).ok_or("that short is gone")?)));
            let (place, project) = match found {
                Ok(found) => found,
                Err(why) => {
                    result = Some(refuse(why));
                    return Changed::Nothing;
                }
            };
            let mut value = describe(&project);
            value["timeline"] = json!(timeline_name(&project));
            value["short"] = json!(project.on.map(|id| id.0));
            value["changeset"] = json!(session.changesets().iter().find(|c| Some(c.id) == place.changeset).map(|c| json!({
                "id": c.id,
                "title": c.title,
                "proposals": c.proposals.iter().map(|p| json!({ "id": p.id, "label": p.label, "conflict": p.conflict })).collect::<Vec<_>>(),
            })));
            result = Some(ok(value));
            Changed::Nothing
        });
        result.expect("with_session runs its closure")
    }

    #[tool(description = "The project's shorts, vertical videos made from parts of the full one, and those you have proposed (`proposed`): each one's id, name, length in seconds, and whether the user has it open. Tools that take a time also take `short`, one of these ids; tools that take clips find where they are by themselves.")]
    fn list_shorts(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>) -> Result<CallToolResult, ErrorData> {
        ok(json!({ "shorts": self.listed(&caller(&context), false) }))
    }

    /// The project's shorts, or its thumbnails, and those `caller` proposes.
    fn listed(&self, caller: &Caller, thumbnails: bool) -> Vec<serde_json::Value> {
        let mut shorts = Vec::new();
        self.desk.with_session(&mut |session| {
            let project = session.project();
            shorts = project.shorts.iter().filter(|s| s.thumbnail == thumbnails).map(|s| {
                // The open one's tracks are the project's.
                let mut there = project.clone();
                let length = there.open(Some(s.id)).map_or(0.0, |()| secs(there.duration()));
                json!({ "id": s.id.0, "name": s.name, "length": length, "open": project.on == Some(s.id), "proposed": false })
            }).collect();
            let mine = session.changesets().iter().filter(|c| c.author == caller.name && c.makes_short() && c.makes.as_ref().is_some_and(|m| m.thumbnail == thumbnails));
            shorts.extend(mine.filter_map(|c| c.makes.as_ref().map(|m| {
                let conflict = c.proposals.iter().find_map(|p| p.conflict.as_ref());
                json!({ "id": m.id.0, "name": m.name, "length": m.length, "open": false, "proposed": true, "conflict": conflict })
            })));
            Changed::Nothing
        });
        shorts
    }

    #[tool(description = "The project's thumbnails, and those you have proposed (`proposed`): each one's id, its name, and whether the user has it open. A thumbnail's id goes in `short` of the tools that take one, and remove_short deletes it.")]
    fn list_thumbnails(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>) -> Result<CallToolResult, ErrorData> {
        ok(json!({ "thumbnails": self.listed(&caller(&context), true) }))
    }

    #[tool(description = "Propose a thumbnail, the 1280×720 picture people choose the video by. Start from a frame of a media file, found with get_transcript, find_shots and get_frames: a face with a clear expression, sharp, with room beside it for words. Or give `like`, a thumbnail's id, for a variant that starts as a copy. Each is a separate proposal the user keeps or turns down. Build on it with the tools that take `short`, using its id (any time will do for `at`): add_title for at most four or five very large words that don't repeat the video's title, place_on_top for an image, add_scene for shapes, cut_out to put the person in front of the words, then set_picture, set_title and set_colour. Everything on it is a still layer. The bottom right corner is under the video's length on YouTube, so keep it clear. Look at it with get_frames at the `moment` given back, at `width` 1280 and again at 168, as it is on a phone.")]
    fn make_thumbnail(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<MakeThumbnail>) -> Result<CallToolResult, ErrorData> {
        let name = p.name.trim().to_string();
        if name.is_empty() {
            return refuse("give it a name");
        }
        if p.media.is_some() != p.at.is_some() || p.media.is_some() == p.like.is_some() {
            return refuse("give `media` and `at` for a frame to start from, or else `like` for a thumbnail to copy");
        }
        let caller = caller(&context);
        let reason = p.reason.trim();
        let label = if reason.is_empty() { "Make the thumbnail".to_string() } else { reason.to_string() };
        let edit = Edit::MakeThumbnail { name: Some(name.clone()), at: p.at, media: p.media.map(MediaId), like: p.like.map(ShortId) };
        let mut made = Err(String::new());
        self.desk.with_session(&mut |session| {
            // One only proposed is there on its own changeset alone.
            if p.like.is_some_and(|id| session.project().short(ShortId(id)).is_none_or(|s| !s.thumbnail)) {
                made = Err("no thumbnail by that id is in the project. One you have proposed can't be copied until the user keeps it: start again from its frame".into());
                return Changed::Nothing;
            }
            let id = session.open_changeset_on(None, &name, &caller.name).expect("the full video's timeline is always there");
            made = match session.propose(id, &label, Intent::Edit { edit: edit.clone() }) {
                Ok(_) => Ok((id, session.staged(id).expect("it was just made").clone())),
                Err(e) => {
                    let _ = session.reject_changeset(id);
                    Err(e.to_string())
                }
            };
            if made.is_ok() { Changed::Changesets } else { Changed::Nothing }
        });
        match made {
            Err(why) => refuse(why),
            Ok((changeset, project)) => ok(json!({
                "short": project.on.map(|id| id.0),
                "changeset": changeset,
                "moment": crate::project::thumbnail::MOMENT,
                "clips": project.tracks.iter().flat_map(|t| &t.clips).map(|c| c.id.0).collect::<Vec<_>>(),
            })),
        }
    }

    #[tool(description = "Propose having a clip that holds one frame of a video, as on a thumbnail, hold another: the one at `at` seconds of the file's own time.")]
    fn pick_frame(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<PickFrame>) -> Result<CallToolResult, ErrorData> {
        self.propose_edit(&context, None, p.label, "Change the frame", Edit::PickFrame { clip: ClipId(p.clip), at: p.at })
    }

    #[tool(description = "Propose a short: a vertical 9:16 video of its own, made from one or more parts of the full video. Give the parts in the media's own seconds, from get_transcript, whole sentences each; a strong line from later can come first. Each short is a separate proposal, which the user keeps or turns down by itself. The footage fills the tall frame, showing the middle of the picture: look with get_frames, and use set_framing where what matters is off to a side. Cards and titles come along, and scenes don't: draw one again with add_scene if the short needs it. The result has the short's id, for the `short` of other tools, everything said in it, and what to put right.")]
    fn make_short(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<MakeShort>) -> Result<CallToolResult, ErrorData> {
        let name = p.name.trim().to_string();
        if name.is_empty() {
            return refuse("give it a name");
        }
        if p.parts.is_empty() {
            return refuse("give at least one part");
        }
        if let Some(r) = p.parts.iter().find(|r| !(r.start.is_finite() && r.end.is_finite() && r.start >= 0.0 && r.end > r.start)) {
            return refuse(format!("{}–{} isn't a stretch of the media: each part needs 0 ≤ start < end", r.start, r.end));
        }
        let mut parts = Vec::new();
        let mut broken = Vec::new();
        for (i, part) in p.parts.iter().enumerate() {
            let words = self.media_path(part.media).and_then(|path| self.transcript(&path).ok());
            let words: Vec<_> = words.iter().flat_map(|t| t.words()).collect();
            let whole = whole_words(&words, part.start, part.end);
            parts.push(Part { media: MediaId(part.media), from: whole.from, to: whole.to });
            broken.extend(whole.before.map(|said| json!({ "part": i, "startsAfter": said })));
            broken.extend(whole.after.map(|said| json!({ "part": i, "endsBefore": said })));
        }
        let caller = caller(&context);
        let reason = p.reason.trim();
        let label = if reason.is_empty() { "Make the short".to_string() } else { reason.to_string() };
        let mut made = Err(String::new());
        self.desk.with_session(&mut |session| {
            let project = {
                let mut full = session.project().clone();
                full.open(None).expect("the full video's timeline is always there");
                full
            };
            let pending = find_place(session, &caller, &Where::Full).is_ok_and(|place| place.changeset.is_some());
            let id = session.open_changeset_on(None, &name, &caller.name).expect("the full video's timeline is always there");
            made = match session.propose(id, &label, Intent::MakeShort { name: name.clone(), parts: parts.clone() }) {
                Ok(_) => Ok((id, session.staged(id).expect("it was just made").clone(), project, pending)),
                Err(e) => {
                    let _ = session.reject_changeset(id);
                    Err(e.to_string())
                }
            };
            if made.is_ok() { Changed::Changesets } else { Changed::Nothing }
        });
        let (changeset, short, full, pending) = match made {
            Ok(made) => made,
            Err(why) => return refuse(why),
        };
        let (transcripts, waiting) = self.heard_in(&short);
        let update = subtitles::update(&short, &transcripts, false);
        let says = update.add.iter().map(|l| l.text.replace('\n', " ")).collect::<Vec<_>>().join(" ");
        let wanted = p.subtitles.unwrap_or(true);
        let mut subtitled = json!(false);
        if wanted && !waiting.is_empty() {
            subtitled = json!(format!("not made: some of what is heard isn't transcribed. {}", waiting.join("; ")));
        } else if wanted && !update.is_empty() {
            let edit = update.edit(false);
            self.desk.with_session(&mut |session| {
                // The user may have turned the short down meanwhile.
                let added = session.propose(changeset, "Subtitles", Intent::Edit { edit: edit.clone() });
                subtitled = added.map_or_else(|e| json!(format!("not made: {e}")), |_| json!(true));
                Changed::Changesets
            });
        }
        let length = secs(short.duration());
        let scenes: Vec<&str> = full.tracks.iter().flat_map(|t| &t.clips).filter(|c| parts.iter().any(|part| shows_with(&full, c, part))).filter_map(|c| c.scene.as_ref()).map(|s| s.name.as_str()).collect();
        let mut notes = Vec::new();
        if length > LONGEST_SHORT {
            notes.push("It is over 3 minutes, which YouTube doesn't take as a short.");
        }
        if !broken.is_empty() {
            notes.push("It starts or ends inside a sentence (`brokenSentences`). If it doesn't make sense there, remove_short it and make it again.");
        }
        if pending {
            notes.push("It is made from the full video as it is, without the changes to that which you have proposed.");
        }
        ok(json!({
            "short": short.on.map(|id| id.0),
            "changeset": changeset,
            "length": length,
            "says": says,
            "subtitles": subtitled,
            "brokenSentences": broken,
            "scenesLeftOut": scenes,
            "clips": short.tracks.iter().filter(|t| t.kind == TrackKind::Video).flat_map(|t| &t.clips).filter(|c| !c.is_drawn()).map(|c| json!({ "id": c.id.0, "start": secs(c.start), "end": secs(c.end()) })).collect::<Vec<_>>(),
            "notes": notes,
        }))
    }

    #[tool(description = "Take back a short or a thumbnail you proposed, or propose deleting one of the project's. The full video and the media files stay as they are.")]
    fn remove_short(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<RemoveShort>) -> Result<CallToolResult, ErrorData> {
        let caller = caller(&context);
        let mut taken_back = false;
        let mut name = None;
        self.desk.with_session(&mut |session| {
            name = session.project().short(ShortId(p.short)).map(|s| s.name.clone());
            let mine = session.changesets().iter().find(|c| c.author == caller.name && c.makes_short() && c.makes.as_ref().is_some_and(|m| m.id.0 == p.short)).map(|c| c.id);
            taken_back = mine.is_some_and(|id| session.reject_changeset(id).is_ok());
            if taken_back { Changed::Changesets } else { Changed::Nothing }
        });
        if taken_back {
            return ok(json!({ "takenBack": p.short }));
        }
        let Some(name) = name else { return refuse(format!("no short {}; list_shorts lists them", p.short)) };
        let label = p.label.unwrap_or_else(|| format!("Delete the short “{name}”"));
        self.propose(&caller, &Where::Full, label, Intent::Edit { edit: Edit::RemoveShort { short: ShortId(p.short) } })
    }

    #[tool(description = "Propose how footage fits a frame of another shape, such as a wide shot in a short: filling it, with `x` for the part of the picture to show; follow, which fills it and keeps the largest face in it as they move, on a Mac; or whole over a blurred copy of itself. Follow suits someone talking, and watches all the clips play, so it takes a while on long ones. Otherwise look at the media with get_frames first to see where the person or thing is, and at the timeline after in any case. It takes the place of the clips' position, size, turn and crop, and of their keyframes. Where the subject changes sides partway, split the clip there and frame each part.")]
    async fn set_framing(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<SetFraming>) -> Result<CallToolResult, ErrorData> {
        let clips: Vec<ClipId> = p.clips.iter().copied().map(ClipId).collect();
        let framing = match p.framing {
            FramingParam::Follow => {
                let project = match self.staged(&context, &Where::Of(p.clips)) {
                    Ok(project) => project,
                    Err(why) => return refuse(why),
                };
                let found = tokio::task::spawn_blocking(move || crate::follow::plan(&project, &clips, &|path| path.into(), &mut |_| true));
                return match found.await.map_err(|e| ErrorData::internal_error(e.to_string(), None))? {
                    Ok(Some((_, without))) if !without.is_empty() => {
                        let without: Vec<_> = without.iter().map(|c| c.0.to_string()).collect();
                        refuse(format!("no face was found in clip {}: frame it another way, and follow in the others", without.join(", ")))
                    }
                    Ok(Some((edit, _))) => self.propose_edit(&context, None, p.label, "Follow the face", edit),
                    Ok(None) => refuse("it was stopped"),
                    Err(why) => refuse(why),
                };
            }
            FramingParam::Fill => Framing::Fill { x: p.x.unwrap_or(0.5), y: p.y.unwrap_or(0.5) },
            FramingParam::Whole => Framing::Whole,
        };
        self.propose_edit(&context, None, p.label, "Change the framing", Edit::Frame { clips, framing })
    }

    #[tool(description = "Quiet stretches in a media file's sound, in the media's own time (seconds from the start of the file). Measured once per file, so trying other thresholds is cheap.")]
    async fn find_silences(&self, Parameters(p): Parameters<FindSilences>) -> Result<CallToolResult, ErrorData> {
        let mut path = None;
        self.desk.with_session(&mut |session| {
            path = session.project().media.get(&MediaId(p.media)).map(|m| m.path.clone());
            Changed::Nothing
        });
        let Some(path) = path else { return refuse(format!("no media {}; get_timeline lists them", p.media)) };
        let desk = self.desk.clone();
        let measured = tokio::task::spawn_blocking(move || desk.index().loudness(&path))
            .await
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        let loudness = match measured {
            Ok(Some(l)) => l,
            Ok(None) => return refuse("that file has no sound"),
            Err(e) => return refuse(format!("couldn't read the sound: {e}")),
        };
        let silences = loudness.silences(p.threshold_db.unwrap_or(-40.0), p.min_duration.unwrap_or(0.5), p.padding.unwrap_or(0.1));
        let total: f64 = silences.iter().map(|s| s.end - s.start).sum();
        ok(json!({
            "media": p.media,
            "duration": loudness.duration(),
            "silences": silences.iter().map(|s| json!({
                "start": (s.start * 1000.0).round() / 1000.0,
                "end": (s.end * 1000.0).round() / 1000.0,
                "peakDb": (s.peak_db * 10.0).round() / 10.0,
            })).collect::<Vec<_>>(),
            "total": (total * 1000.0).round() / 1000.0,
        }))
    }

    #[tool(description = "The shots in a media file's picture: where it cuts to something else, in the media's own time (seconds from the start of the file). Found once per file; the first call on a long file takes a while.")]
    async fn find_shots(&self, Parameters(p): Parameters<FindShots>) -> Result<CallToolResult, ErrorData> {
        let Some(path) = self.media_path(p.media) else { return refuse(format!("no media {}; get_timeline lists them", p.media)) };
        let desk = self.desk.clone();
        let found = tokio::task::spawn_blocking(move || desk.index().shots(&path))
            .await
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        let shots = match found {
            Ok(Some(s)) => s,
            Ok(None) => return refuse("that file has no picture"),
            Err(e) => return refuse(format!("couldn't read the picture: {e}")),
        };
        let round = |t: f64| (t * 1000.0).round() / 1000.0;
        ok(json!({
            "media": p.media,
            "duration": round(shots.duration),
            "shots": shots.spans().iter().map(|&(a, b)| json!({ "start": round(a), "end": round(b) })).collect::<Vec<_>>(),
        }))
    }

    #[tool(description = "Look at the picture: JPEG frames at the given times, on the timeline (as it would be with your proposed changes) or inside one media file. Use it to check what is on screen, find a moment, or see how a cut looks.")]
    async fn get_frames(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<GetFrames>) -> Result<CallToolResult, ErrorData> {
        if p.times.is_empty() || p.times.len() > MAX_FRAMES {
            return refuse(format!("give between 1 and {MAX_FRAMES} times"));
        }
        if p.times.iter().any(|t| !t.is_finite() || *t < 0.0) {
            return refuse("times are seconds from 0");
        }
        let width = p.width.unwrap_or(512).clamp(64, 1280);
        let source = match p.media {
            Some(id) => match self.media_path(id) {
                Some(path) => Ok(path),
                None => return refuse(format!("no media {id}; get_timeline lists them")),
            },
            None => {
                let project = match self.staged(&context, &Where::short(p.short)) {
                    Ok(project) => Arc::new(project),
                    Err(why) => return refuse(why),
                };
                if project.duration().0 <= 0 {
                    return refuse("the timeline is empty");
                }
                Err(project)
            }
        };
        let times = p.times.clone();
        let made = tokio::task::spawn_blocking(move || -> Result<Vec<Vec<u8>>, String> {
            match source {
                Ok(path) => times
                    .iter()
                    .map(|&t| stills::media_frame(&path, t).and_then(|f| stills::jpeg(&f, width)).map_err(|e| e.to_string()))
                    .collect(),
                Err(project) => {
                    let pictures = stills::timeline_pictures(project, &times).map_err(|e| e.to_string())?;
                    stills::picture_jpegs(&pictures, width)
                }
            }
        })
        .await
        .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        let jpegs = match made {
            Ok(j) => j,
            Err(e) => return refuse(format!("couldn't make the pictures: {e}")),
        };
        let place = if p.media.is_some() { "media time" } else { "timeline" };
        let mut content = Vec::new();
        for (t, jpeg) in p.times.iter().zip(&jpegs) {
            content.push(ContentBlock::text(format!("{place} {t:.3} s")));
            content.push(ContentBlock::image(stills::base64(jpeg), "image/jpeg"));
        }
        Ok(CallToolResult::success(content))
    }

    #[tool(description = "Write down what you saw in a stretch of a media file (from get_frames), so you and later sessions can search it with search_descriptions instead of looking again. Describing exactly the same stretch again replaces your earlier words. Doesn't change the edit.")]
    fn describe_media(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<DescribeMedia>) -> Result<CallToolResult, ErrorData> {
        let Some(path) = self.media_path(p.media) else { return refuse(format!("no media {}; get_timeline lists them", p.media)) };
        match self.desk.index().descriptions.describe(&path, p.start, p.end, &p.text, &caller(&context).name) {
            Ok(()) => ok(json!({ "media": p.media, "start": p.start, "end": p.end, "kept": true })),
            Err(e) => refuse(e.to_string()),
        }
    }

    #[tool(description = "What has been written about a media file's picture with describe_media, in media time order.")]
    fn get_descriptions(&self, Parameters(p): Parameters<GetDescriptions>) -> Result<CallToolResult, ErrorData> {
        let Some(path) = self.media_path(p.media) else { return refuse(format!("no media {}; get_timeline lists them", p.media)) };
        let (start, end) = (p.start.unwrap_or(0.0), p.end.unwrap_or(f64::INFINITY));
        if start.is_nan() || end.is_nan() || end < start {
            return refuse("start must come before end");
        }
        let found = self.desk.index().descriptions.between(&path, start, end);
        ok(json!({ "media": p.media, "descriptions": found }))
    }

    #[tool(description = "Find stretches of footage by what was written about their picture with describe_media. Every word must appear.")]
    fn search_descriptions(&self, Parameters(p): Parameters<SearchDescriptions>) -> Result<CallToolResult, ErrorData> {
        let mut media: Vec<(u64, std::path::PathBuf)> = Vec::new();
        self.desk.with_session(&mut |session| {
            media = session
                .project()
                .media
                .values()
                .filter(|m| m.has_video && p.media.is_none_or(|id| id == m.id.0))
                .map(|m| (m.id.0, m.path.clone()))
                .collect();
            Changed::Nothing
        });
        if let Some(id) = p.media
            && media.is_empty()
        {
            return refuse(format!("no video media {id}; get_timeline lists them"));
        }
        let mut matches = Vec::new();
        for (id, path) in media {
            for d in self.desk.index().descriptions.search(&path, &p.words) {
                matches.push(json!({ "media": id, "start": d.start, "end": d.end, "text": d.text, "author": d.author }));
            }
        }
        ok(json!({ "matches": matches }))
    }

    #[tool(description = "The project's scripts: ids, names and how long each is in spoken words.")]
    fn list_scripts(&self) -> Result<CallToolResult, ErrorData> {
        let mut scripts = Vec::new();
        self.desk.with_session(&mut |session| {
            scripts = session.project().scripts.iter().map(|d| json!({
                "id": d.id.0,
                "name": d.name,
                "words": crate::script::parse(&d.source).words.len(),
            })).collect();
            Changed::Nothing
        });
        ok(json!({ "scripts": scripts }))
    }

    #[tool(description = "Read a script the user wrote for this video. Paragraphs are spoken lines; cues (`_{...}_` in the text) are instructions for the edit, anchored between spoken words (afterWord/beforeWord are word indices, `after` is the words just before); notes are questions for the author, never spoken. Sections follow `## Heading` or `---`. Reading only: scripts aren't changed through tools.")]
    fn read_script(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<ReadScript>) -> Result<CallToolResult, ErrorData> {
        let caller = caller(&context);
        let mut result = None;
        self.desk.with_session(&mut |session| {
            let project = &seen_usually(session, &caller);
            let scripts = &project.scripts;
            let doc = match p.script {
                Some(id) => scripts.iter().find(|d| d.id.0 == id),
                None => scripts.first(),
            };
            result = Some(match doc {
                Some(doc) => ok(describe_script(doc, p.words.unwrap_or(false), project)),
                None if scripts.is_empty() => refuse("this project has no scripts yet"),
                None => refuse(format!("no script {}; list_scripts lists them", p.script.unwrap_or_default())),
            });
            Changed::Nothing
        });
        result.expect("with_session runs its closure")
    }

    #[tool(description = "Line a script up with the footage: for each sentence of the script, every take of it in the transcripts (retakes included), in the order they were said. Each take has an id (use it to choose takes), its media and media-time start and end, coverage (share of the sentence's words said), quality 0 to 1, and flags such as words left out, restarts, added words and long pauses. `best` is the suggested take: the highest quality, the later one when two are close, since later takes are usually the keeper. Check the flagged ones with get_frames or get_transcript before trusting them. Reading only.")]
    fn align_script(&self, Parameters(p): Parameters<AlignScript>) -> Result<CallToolResult, ErrorData> {
        let Aligned { doc, script, sentences, takes, pending, .. } = match self.aligned(p.script, p.media.as_deref()) {
            Ok(a) => a,
            Err(why) => return refuse(why),
        };
        let round = |x: f64| (x * 1000.0).round() / 1000.0;
        let out: Vec<_> = sentences
            .iter()
            .zip(&takes)
            .enumerate()
            .map(|(i, (range, takes))| {
                let text = script.words[range.clone()].iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
                let cues: Vec<usize> =
                    script.cues.iter().filter(|c| c.after_word.is_some_and(|w| range.contains(&w))).map(|c| c.number).collect();
                let best = crate::align::best(takes).map(|t| take_id(t.media, t.start));
                json!({
                    "index": i,
                    "text": text,
                    "words": [range.start, range.end],
                    "section": script.words[range.start].section,
                    "cuesAfter": cues,
                    "takes": takes.iter().map(|t| json!({
                        "take": take_id(t.media, t.start),
                        "media": t.media,
                        "start": round(t.start),
                        "end": round(t.end),
                        "coverage": round(t.coverage),
                        "quality": (t.quality * 100.0).round() / 100.0,
                        "flags": t.flags,
                    })).collect::<Vec<_>>(),
                    "best": best,
                })
            })
            .collect();
        let unsaid: Vec<usize> = takes.iter().enumerate().filter(|(_, t)| t.is_empty()).map(|(i, _)| i).collect();
        ok(json!({ "script": doc.id.0, "sentences": out, "unsaid": unsaid, "notTranscribed": pending }))
    }

    #[tool(description = "Say what script cues are, for the cue sheet and the edit: performance (already in the footage), text, card, illustration, screen (a recording the user supplies), pacing (a beat; give `hold`, the seconds of silence to keep, which assemble honours) or asset (a photo or clip the user supplies), with a short plan the user sees. Classify cues before assembling. One proposal in your changeset; read_script shows them as you've set them.")]
    fn set_cues(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<SetCues>) -> Result<CallToolResult, ErrorData> {
        if p.cues.is_empty() {
            return refuse("give at least one cue");
        }
        let caller = caller(&context);
        let mut found = Err(String::new());
        self.desk.with_session(&mut |session| {
            let project = &seen_usually(session, &caller);
            found = match p.script {
                Some(id) => project.scripts.iter().find(|d| d.id.0 == id),
                None => project.scripts.first(),
            }
            .cloned()
            .ok_or_else(|| match p.script {
                Some(id) => format!("no script {id}; list_scripts lists them"),
                None => "this project has no scripts yet".into(),
            });
            Changed::Nothing
        });
        let doc = match found {
            Ok(doc) => doc,
            Err(why) => return refuse(why),
        };
        let parsed = crate::script::parse(&doc.source);
        let mut entries = Vec::new();
        for c in &p.cues {
            let Some(i) = parsed.cues.iter().position(|q| q.number == c.number) else {
                return refuse(format!("the script has no cue {}; it has {}", c.number, parsed.cues.len()));
            };
            let kind = match c.kind {
                CueType::Performance => CueKind::Performance,
                CueType::Text => CueKind::Text,
                CueType::Card => CueKind::Card,
                CueType::Illustration => CueKind::Illustration,
                CueType::Screen => CueKind::Screen,
                CueType::Pacing => CueKind::Pacing,
                CueType::Asset => CueKind::Asset,
            };
            let hold = match (kind, c.hold) {
                (_, Some(h)) if !(h.is_finite() && (0.0..=10.0).contains(&h)) => {
                    return refuse(format!("cue {}: hold is seconds of silence, from 0 to 10", c.number));
                }
                (CueKind::Pacing, h) => h,
                (_, Some(_)) => return refuse(format!("cue {}: only pacing cues hold", c.number)),
                (_, None) => None,
            };
            let shot = matches!(kind, CueKind::Screen | CueKind::Asset);
            let length = match (shot, c.length) {
                (_, Some(l)) if !(l.is_finite() && l > 0.0 && l <= 600.0) => {
                    return refuse(format!("cue {}: length is the shot's seconds, more than 0 and at most 600", c.number));
                }
                (true, l) => Some(l.unwrap_or(4.0)),
                (false, Some(_)) => return refuse(format!("cue {}: only screen and asset cues have a length", c.number)),
                (false, None) => None,
            };
            entries.push(CueEntry {
                key: cue_key(doc.id, &parsed, i),
                class: CueClass { kind, plan: c.plan.trim().to_string(), hold, length },
            });
        }
        let n = entries.len();
        let label = if n == 1 { format!("Cue {}: {}", p.cues[0].number, kind_name(entries[0].class.kind)) } else { format!("Classify {n} cues") };
        self.propose(&caller, &Where::Usual, label, Intent::SetCues { cues: entries })
    }

    #[tool(description = "The shots the user must supply for a script: its screen and asset cues, as you've classified them, with how long each runs and its placeholders on the timeline (marker id, timeline start, filled or not). Use it to tell the user what to record, and to fill placeholders with fill_shot when files arrive. Reading only.")]
    fn get_shot_list(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<ShotList>) -> Result<CallToolResult, ErrorData> {
        let caller = caller(&context);
        let mut result = None;
        self.desk.with_session(&mut |session| {
            let project = &seen_usually(session, &caller);
            let doc = match p.script {
                Some(id) => project.scripts.iter().find(|d| d.id.0 == id),
                None => project.scripts.first(),
            };
            result = Some(match doc {
                Some(doc) => ok(json!({ "script": doc.id.0, "shots": shot_list(project, doc) })),
                None if project.scripts.is_empty() => refuse("this project has no scripts yet"),
                None => refuse(format!("no script {}; list_scripts lists them", p.script.unwrap_or_default())),
            });
            Changed::Nothing
        });
        result.expect("with_session runs its closure")
    }

    #[tool(description = "Propose filling a placeholder (from get_shot_list) with a file the user supplied: its picture from `from` seconds, for the placeholder's length, on the video track above the footage, so the talking footage's sound plays on underneath. Look at the file with get_frames first to pick where the shot starts. Goes into your changeset for the user to review.")]
    fn fill_shot(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<FillShot>) -> Result<CallToolResult, ErrorData> {
        let from = p.from.unwrap_or(0.0);
        if !(from.is_finite() && from >= 0.0) {
            return refuse("from is seconds into the file, 0 or more");
        }
        let label = p.label.unwrap_or_else(|| "Fill a placeholder".into());
        self.propose(
            &caller(&context),
            &Where::Usual,
            label,
            Intent::Fill { marker: crate::project::MarkerId(p.marker), media: MediaId(p.media), from },
        )
    }

    #[tool(description = "Propose a first cut from chosen takes: each sentence's take, trimmed to its words with silences longer than `pause` closed up, put one after another at the end of the timeline in script order (picture on V1, sound alone on A1). A take that carries straight on from the one before joins it without a cut. Each sentence is its own proposal, labelled with your reason, so the user can leave lines out. Takes come from align_script; check doubtful ones with get_frames first. Goes into your changeset for the user to review.")]
    fn assemble(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<Assemble>) -> Result<CallToolResult, ErrorData> {
        if p.picks.is_empty() {
            return refuse("pick at least one take");
        }
        let pause = p.pause.unwrap_or(0.4);
        if !(pause.is_finite() && (0.0..=5.0).contains(&pause)) {
            return refuse("pause is seconds of silence to keep, from 0 to 5");
        }
        let mut picks = p.picks;
        picks.sort_by_key(|k| k.sentence);
        if let Some(w) = picks.windows(2).find(|w| w[0].sentence == w[1].sentence) {
            return refuse(format!("sentence {} is picked twice; choose one take for it", w[0].sentence));
        }
        let only: Vec<u64> = picks.iter().filter_map(|k| parse_take_id(&k.take).map(|(m, _)| m)).collect();
        let a = match self.aligned(p.script, Some(&only)) {
            Ok(a) => a,
            Err(why) => return refuse(why),
        };
        let caller = caller(&context);
        let mut classes = Vec::new();
        self.desk.with_session(&mut |session| {
            classes = seen_usually(session, &caller).cues;
            Changed::Nothing
        });
        // Work everything out before proposing anything, so a bad pick
        // leaves the changeset as it was.
        let mut placed = Vec::new();
        for pick in &picks {
            let Some(takes) = a.takes.get(pick.sentence) else {
                return refuse(format!("there's no sentence {}; align_script numbers them from 0", pick.sentence));
            };
            let Some(take) = takes.iter().find(|t| take_id(t.media, t.start) == pick.take) else {
                return refuse(format!(
                    "{} isn't a take of sentence {}; its takes are {}",
                    pick.take,
                    pick.sentence,
                    if takes.is_empty() { "none".into() } else { takes.iter().map(|t| take_id(t.media, t.start)).collect::<Vec<_>>().join(", ") }
                ));
            };
            let heard = a.heard.iter().find(|(id, _)| *id == take.media).map(|(_, w)| w.as_slice()).unwrap_or_default();
            let range = &a.sentences[pick.sentence];
            // Pacing cues in this line keep their silence.
            let holds: Vec<(f64, f64)> = a
                .script
                .cues
                .iter()
                .enumerate()
                .filter_map(|(i, c)| {
                    let hold = classes.iter().find(|e| e.key == cue_key(a.doc.id, &a.script, i))?.class.hold?;
                    Some((crate::align::cue_time(take, range, c.after_word, c.before_word)?, hold))
                })
                .collect();
            let ranges = crate::align::keep(take, heard, pause, &holds);
            let text: Vec<&str> = a.script.words[range.clone()].iter().map(|w| w.text.as_str()).collect();
            let mut line = text.iter().take(8).copied().collect::<Vec<_>>().join(" ");
            if text.len() > 8 {
                line.push('…');
            }
            let mut label = format!("“{line}” from {}", clock(take.start));
            if let Some(why) = pick.reason.as_deref().map(str::trim).filter(|r| !r.is_empty()) {
                label.push_str(" · ");
                label.push_str(why);
            }
            let marks = a
                .script
                .cues
                .iter()
                .enumerate()
                .filter_map(|(i, c)| {
                    let at = crate::align::cue_time(take, range, c.after_word, c.before_word)?;
                    let length = classes.iter().find(|e| e.key == cue_key(a.doc.id, &a.script, i)).and_then(|e| e.class.length);
                    Some(Mark { at, label: c.text.clone(), cue: Some(CueRef { script: a.doc.id, number: c.number }), length })
                })
                .collect();
            placed.push((label, Intent::Place { media: MediaId(take.media), ranges, marks }));
        }
        let mut results = Vec::new();
        for (label, intent) in placed {
            let result = self.propose(&caller, &Where::Usual, label, intent)?;
            if result.is_error == Some(true) {
                return Ok(result);
            }
            results.push(result);
        }
        let title = format!("First cut of {}", a.doc.name);
        self.desk.with_session(&mut |session| {
            if let Ok(Place { changeset: Some(id), .. }) = find_place(session, &caller, &Where::Usual) {
                let _ = session.rename_changeset(id, &title);
            }
            Changed::Changesets
        });
        let skipped: Vec<usize> = (0..a.sentences.len()).filter(|i| !picks.iter().any(|k| k.sentence == *i)).collect();
        ok(json!({
            "proposed": results.len(),
            "title": title,
            "skipped": skipped,
            "note": "Proposed, one proposal per sentence. Call get_timeline to see the cut as it would be.",
        }))
    }

    #[tool(description = "What is said in a media file: sentences (and optionally each word) with their times in the media's own seconds. Transcribed in the background; if it isn't ready yet this says so.")]
    fn get_transcript(&self, Parameters(p): Parameters<GetTranscript>) -> Result<CallToolResult, ErrorData> {
        let Some(path) = self.media_path(p.media) else { return refuse(format!("no media {}; get_timeline lists them", p.media)) };
        let transcript = match self.transcript(&path) {
            Ok(t) => t,
            Err(why) => return refuse(why),
        };
        let (start, end) = (p.start.unwrap_or(0.0), p.end.unwrap_or(f64::INFINITY));
        if start.is_nan() || end.is_nan() || end < start {
            return refuse("start must come before end");
        }
        let with_words = p.words.unwrap_or(false);
        let segments: Vec<_> = transcript
            .between(start, end)
            .map(|s| {
                let mut value = json!({ "start": s.start, "end": s.end, "text": s.text.trim() });
                if with_words {
                    value["words"] = s.words.iter().map(|w| json!({ "start": w.start, "end": w.end, "text": w.text.trim() })).collect();
                }
                value
            })
            .collect();
        ok(json!({ "media": p.media, "language": transcript.language, "segments": segments }))
    }

    #[tool(description = "Find where a phrase is said in the project's media, as whole words in order. Returns each place in media time with its sentence. Media not transcribed yet are listed separately.")]
    fn search_transcript(&self, Parameters(p): Parameters<SearchTranscript>) -> Result<CallToolResult, ErrorData> {
        let mut media: Vec<(u64, std::path::PathBuf)> = Vec::new();
        self.desk.with_session(&mut |session| {
            media = session
                .project()
                .media
                .values()
                .filter(|m| m.has_audio && p.media.is_none_or(|id| id == m.id.0))
                .map(|m| (m.id.0, m.path.clone()))
                .collect();
            Changed::Nothing
        });
        if let Some(id) = p.media
            && media.is_empty()
        {
            return refuse(format!("no media {id} with sound; get_timeline lists them"));
        }
        let mut matches = Vec::new();
        let mut pending = Vec::new();
        for (id, path) in media {
            match self.transcript(&path) {
                Ok(t) => matches.extend(t.search(&p.phrase).into_iter().map(|m| {
                    json!({ "media": id, "start": m.start, "end": m.end, "text": m.text, "sentence": m.context })
                })),
                Err(why) => pending.push(json!({ "media": id, "why": why })),
            }
        }
        ok(json!({ "matches": matches, "notTranscribed": pending }))
    }

    #[tool(description = "Propose taking stretches of a media file's own time out of the timeline, wherever its sound plays them (or its picture shows them, if it has no sound on the timeline), closing the gaps on every track so they stay in sync. Use this for silences, filler and retakes: media time stays right however the timeline changes. Goes into your changeset for the user to review.")]
    fn cut_media_ranges(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<CutMedia>) -> Result<CallToolResult, ErrorData> {
        if p.ranges.is_empty() {
            return refuse("give at least one range");
        }
        if let Some(r) = p.ranges.iter().find(|r| !(r.start.is_finite() && r.end.is_finite() && r.start >= 0.0 && r.end > r.start)) {
            return refuse(format!("{}–{} isn't a stretch of the media: each range needs 0 ≤ start < end", r.start, r.end));
        }
        let n = p.ranges.len();
        let label = p.label.unwrap_or_else(|| format!("Cut {n} range{}", if n == 1 { "" } else { "s" }));
        let ranges = p.ranges.iter().map(|r| (r.start, r.end)).collect();
        self.propose(&caller(&context), &Where::short(p.short), label, Intent::CutSource { media: MediaId(p.media), ranges })
    }

    #[tool(description = "Propose bringing back something that was cut, whole or in part. get_timeline lists what was cut under `cuts`; to find what was said there, read the transcript for those times. Every track makes room, so they stay in sync.")]
    fn restore_cut(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<RestoreCut>) -> Result<CallToolResult, ErrorData> {
        self.propose_edit(&context, p.short, p.label, "Restore a cut", Edit::Restore { media: MediaId(p.media), from: p.from, to: p.to, at: p.at })
    }

    #[tool(description = "Propose splitting clips at a timeline time (seconds), or every clip under it when no clips are given.")]
    fn split_clips(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<Split>) -> Result<CallToolResult, ErrorData> {
        let clips = p.clips.unwrap_or_default().into_iter().map(ClipId).collect();
        self.propose_edit(&context, p.short, p.label, "Split", Edit::Split { at: p.at, clips })
    }

    #[tool(description = "Propose removing clips. With ripple, their time is taken out of every track and later clips move up.")]
    fn delete_clips(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<DeleteClips>) -> Result<CallToolResult, ErrorData> {
        let clips = p.clips.into_iter().map(ClipId).collect();
        let default = if p.ripple { "Ripple delete" } else { "Delete" };
        self.propose_edit(&context, None, p.label, default, Edit::Delete { clips, ripple: p.ripple })
    }

    #[tool(description = "Propose moving one edge of a clip to a timeline time (seconds). It stops at the media's ends and at neighbouring clips.")]
    fn trim_clip(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<TrimClip>) -> Result<CallToolResult, ErrorData> {
        let edge = match p.edge {
            EdgeParam::Start => Edge::Start,
            EdgeParam::End => Edge::End,
        };
        self.propose_edit(&context, None, p.label, "Trim", Edit::Trim { clip: ClipId(p.clip), edge, to: p.to })
    }

    #[tool(description = "Propose slipping clips: they stay where they are and as long as they are, and show an earlier or later part of their media. For a shot that starts a moment too soon, or a cutaway whose best part is just outside it. Give a picture and its detached sound together. It stops at the media's ends.")]
    fn slip_clips(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<SlipClips>) -> Result<CallToolResult, ErrorData> {
        let clips = p.clips.into_iter().map(ClipId).collect();
        self.propose_edit(&context, None, p.label, "Slip", Edit::Slip { clips, by: p.by })
    }

    #[tool(description = "Propose moving the cut between a clip and the one that follows right on: one gets longer as the other gets shorter, and nothing else moves. It stops where either has no more media.")]
    fn roll_cut(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<RollCut>) -> Result<CallToolResult, ErrorData> {
        self.propose_edit(&context, None, p.label, "Move the cut", Edit::Roll { clip: ClipId(p.clip), to: p.to })
    }

    #[tool(description = "Propose a marker on a moment of the footage, for the user to find it by, such as a strong line or something to check. It stays with that moment however the timeline is cut. get_timeline lists the markers there are.")]
    fn add_marker(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<AddMarker>) -> Result<CallToolResult, ErrorData> {
        let label = p.label.unwrap_or_else(|| format!("Mark “{}”", p.name.trim()));
        self.propose_edit(&context, None, Some(label), "", Edit::AddMarker { at: p.at, media: Some(MediaId(p.media)), label: Some(p.name) })
    }

    #[tool(description = "Propose deleting a marker.")]
    fn remove_marker(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<RemoveMarker>) -> Result<CallToolResult, ErrorData> {
        self.propose_edit(&context, None, p.label, "Delete a marker", Edit::RemoveMarker { marker: crate::project::MarkerId(p.marker) })
    }

    #[tool(description = "Propose moving clips by some seconds (negative is earlier), and onto another track if given. They stop against other clips.")]
    fn move_clips(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<MoveClips>) -> Result<CallToolResult, ErrorData> {
        let clips = p.clips.into_iter().map(ClipId).collect();
        self.propose_edit(&context, None, p.label, "Move", Edit::Move { clips, by: p.by, track: p.track.map(TrackId) })
    }

    #[tool(description = "Propose changing how loud clips are: their volume in decibels, and fades at their ends, such as music faded out at the end. For music that drops by itself under speech, set its track's duck with set_track.")]
    fn set_volume(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<SetVolume>) -> Result<CallToolResult, ErrorData> {
        let clips = p.clips.into_iter().map(ClipId).collect();
        self.propose_edit(&context, None, p.label, "Change volume", Edit::SetLevel { clips, gain: p.volume, fade_in: p.fade_in, fade_out: p.fade_out, at: None })
    }

    #[tool(description = "Propose changing where and how clips' pictures are drawn: position, size, turn, opacity and crop. For picture in picture, punch-ins, split screens and see-through overlays. Clips on tracks listed first in get_timeline are drawn over those on later ones. Check the result with get_frames.")]
    fn set_picture(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<SetPicture>) -> Result<CallToolResult, ErrorData> {
        let clips = p.clips.into_iter().map(ClipId).collect();
        let crop = CropChange { left: p.crop.left, top: p.crop.top, right: p.crop.right, bottom: p.crop.bottom };
        let change = PlacementChange { x: p.x, y: p.y, scale: p.scale, rotation: p.rotation, opacity: p.opacity, crop };
        self.propose_edit(&context, None, p.label, "Change the picture", Edit::Place { clips, change, reset: p.reset, at: None })
    }

    #[tool(description = "Propose making something about clips change as they play, with keyframes: a slow push in (scale 1 to 1.15), a pan, a title that slides in, a picture that fades, music that swells. It holds its first value before the first keyframe and its last after the last. set_picture, set_colour and set_volume take a property's keyframes off when they set it. Check it with get_frames at a few times.")]
    fn animate(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<Animate>) -> Result<CallToolResult, ErrorData> {
        let clips = p.clips.into_iter().map(ClipId).collect();
        let key = |k: KeyframeParam| NewKey { at: k.at, value: k.value, ease: k.ease };
        let changes = p.animations.into_iter().map(|a| Animation { prop: a.property, keys: a.keyframes.into_iter().map(key).collect() }).collect();
        self.propose_edit(&context, None, p.label, "Animate", Edit::Animate { clips, changes })
    }

    #[tool(description = "Propose changing clips' colours: exposure, contrast, bright and dark parts, warmth, tint and saturation. For shots that are too dark, too blue, or don't match the ones beside them. Look at them with get_frames before and after.")]
    fn set_colour(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<SetColour>) -> Result<CallToolResult, ErrorData> {
        let clips = p.clips.into_iter().map(ClipId).collect();
        let or = |v: Option<f64>| v.or(p.reset.then_some(0.0));
        let change = GradeChange {
            exposure: or(p.exposure),
            contrast: or(p.contrast),
            highlights: or(p.highlights),
            shadows: or(p.shadows),
            temperature: or(p.temperature),
            tint: or(p.tint),
            saturation: or(p.saturation),
            lut: None,
        };
        self.propose_edit(&context, None, p.label, "Change the colour", Edit::Grade { clips, change, reset: false, at: None })
    }

    #[tool(description = "Propose cutting the subject of a picture, such as a person and what they hold, out of what is behind it, on a Mac. For an image or a clip that holds one frame, as thumbnails' layers are; not for moving footage. On a thumbnail, `front` puts the subject in front of the words, which then go behind their head or shoulder: keep enough of each word showing to read it. Check the edges with get_frames.")]
    async fn cut_out(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<CutOutClip>) -> Result<CallToolResult, ErrorData> {
        let color = match p.outline_color.as_deref().map(str::parse::<crate::project::Color>).transpose() {
            Ok(color) => color,
            Err(why) => return refuse(why),
        };
        let clip = ClipId(p.clip);
        let outlined = p.outline.is_some() || color.is_some();
        if p.how == CutOutParam::Undo {
            return self.propose_edit(&context, None, p.label, "Undo a cut-out", Edit::CutOut { clips: vec![clip], on: false, outline: None, color: None });
        }
        if p.how == CutOutParam::Front && outlined {
            return refuse("put it in front first, and then give the new clip its outline with `cut`");
        }
        let project = match self.staged(&context, &Where::Of(vec![p.clip])) {
            Ok(project) => project,
            Err(why) => return refuse(why),
        };
        let found = tokio::task::spawn_blocking(move || {
            let (_, held) = project.clip(clip).ok_or("no clip has that id")?;
            crate::preview::cutout::finds(&project, held, &|path| path.into())
        });
        match found.await.map_err(|e| ErrorData::internal_error(e.to_string(), None))? {
            Err(why) => refuse(why),
            Ok(false) => refuse("nothing in that picture stands out enough to cut out: try another frame"),
            Ok(true) if p.how == CutOutParam::Front => self.propose_edit(&context, None, p.label, "Put the subject in front", Edit::InFront { clip }),
            Ok(true) => self.propose_edit(&context, None, p.label, "Cut out the subject", Edit::CutOut { clips: vec![clip], on: true, outline: p.outline, color }),
        }
    }

    #[tool(description = "Propose laying a video or still image from the project over what is on the timeline at a time, on a track above it, moving nothing. It fills the frame at first: get_timeline shows the new clip, and set_picture makes it smaller or moves it. A video's sound plays too; set_volume turns it down.")]
    fn place_on_top(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<PlaceOnTop>) -> Result<CallToolResult, ErrorData> {
        let edit = Edit::Overlay { media: MediaId(p.media), at: p.at, from: p.from, length: p.length };
        self.propose_edit(&context, p.short, p.label, "Add on top", edit)
    }

    #[tool(description = "Propose adding words on screen at a time, on a track above what is there: a title, a card that covers the picture, a lower third naming someone, or a caption. get_timeline then shows it as a clip with a title and no media: set_title changes it, set_picture moves, turns or fades it, and trim_clip changes how long it shows. Check it with get_frames.")]
    fn add_title(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<AddTitle>) -> Result<CallToolResult, ErrorData> {
        let style = match p.style {
            StyleParam::Title => TitleStyle::Title,
            StyleParam::Card => TitleStyle::Card,
            StyleParam::LowerThird => TitleStyle::LowerThird,
            StyleParam::Caption => TitleStyle::Caption,
        };
        // Never the style's stand-in words.
        let title = match p.look.change(Some(p.text), Some(p.detail.unwrap_or_default())) {
            Ok(title) => Box::new(title),
            Err(why) => return refuse(why),
        };
        let change = PlacementChange { x: p.x, y: p.y, ..Default::default() };
        self.propose_edit(&context, p.short, p.label, "Add a title", Edit::AddTitle { at: p.at, length: p.length, style, title, change })
    }

    #[tool(description = "Propose changing what titles say or how they look. What isn't given stays as it is.")]
    fn set_title(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<SetTitle>) -> Result<CallToolResult, ErrorData> {
        let clips = p.clips.into_iter().map(ClipId).collect();
        match p.look.change(p.text, p.detail) {
            Ok(change) => self.propose_edit(&context, None, p.label, "Change a title", Edit::SetTitle { clips, change: Box::new(change) }),
            Err(why) => refuse(why),
        }
    }

    #[tool(description = "The cards there are, for add_card: what each is for, what its text and its smaller line are, and what of it comes on as it is said. Reading only.")]
    fn list_templates(&self) -> Result<CallToolResult, ErrorData> {
        let templates = TemplateParam::ALL.map(|t| {
            let (purpose, text, detail, parts) = t.about();
            json!({ "template": t.template(), "for": purpose, "text": text, "detail": detail, "comesOnAsSaid": parts })
        });
        ok(json!({ "templates": templates, "longest": Card::LONGEST }))
    }

    #[tool(description = "Propose adding a card: words, a name, a link, a callout, a quote, a list or a photo from a template (see list_templates), which comes on and goes off by itself, on a track above what is there. For a script's cue, give its number: the card starts where the cue falls, and each point of a list or word of a text comes on as it is said. The result says which were heard, and its clip's id, and `cueAlsoAt` where else the cue falls when its footage is in the timeline more than once: it goes in the last of them, which is the cut when the whole recording is still before it; give `at` for another. Cards all share the project's look (set_look). get_timeline shows it as a clip with a card and no media. Check it with get_frames a second or two after it starts, and at its last beat.")]
    fn add_card(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<AddCard>) -> Result<CallToolResult, ErrorData> {
        let project = match self.staged(&context, &Where::short(p.short)) {
            Ok(project) => project,
            Err(why) => return refuse(why),
        };
        let (key, at, elsewhere) = match place_for(&project, p.script, p.cue, p.at) {
            Ok(place) => place,
            Err(why) => return refuse(why),
        };
        if p.length.is_some_and(|v| !v.is_finite() || v < 0.0) {
            return refuse("times are timeline seconds, from 0");
        }
        // Never the template's stand-in words.
        let mut change = match card_change(Some(p.text), Some(p.detail.unwrap_or_default()), p.motion, p.picture) {
            Ok(change) => change,
            Err(why) => return refuse(why),
        };
        let template = p.template.template();
        let card = change.of(Card::new(template));
        let to = at + p.length.unwrap_or(LISTEN_SECS);
        let (said, timing) = match self.beats(&project, &card, p.timing, p.beats.as_deref(), at, to) {
            Ok(found) => found,
            Err(why) => return refuse(why),
        };
        let length = p.length.unwrap_or_else(|| (said.until + AFTER_SAID_SECS - at).max(TITLE_SECS));
        change.beats = Some(said.beats);
        let default = p.cue.map_or_else(|| "Add a card".into(), |n| format!("Card for cue {n}"));
        let edit = Edit::AddCard { at, length: Some(length), template, card: change, cue: key };
        let result = self.propose_edit(&context, p.short, p.label, &default, edit)?;
        let clip = self.added(&context, &Where::short(p.short), &project);
        Ok(with(result, json!({ "clip": clip, "at": at, "length": length, "partsComeOn": timing, "cueAlsoAt": elsewhere, "forNoCue": for_no_cue(&project, p.cue) })))
    }

    #[tool(description = "Propose changing what cards say, how they move, or when their parts come on. What isn't given stays as it is. trim_clip changes how long one shows, and set_picture moves, sizes or fades it.")]
    fn set_card(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<SetCard>) -> Result<CallToolResult, ErrorData> {
        let mut change = match card_change(p.text, p.detail, p.motion, p.picture) {
            Ok(change) => change,
            Err(why) => return refuse(why),
        };
        let mut clips: Vec<ClipId> = p.clips.into_iter().map(ClipId).collect();
        let mut timing = None;
        if p.timing.is_some() || p.beats.is_some() {
            let project = match self.staged(&context, &Where::Of(clips.iter().map(|c| c.0).collect())) {
                Ok(project) => project,
                Err(why) => return refuse(why),
            };
            let [clip] = clips[..] else { return refuse("time one card at a time") };
            let found = project.clip(clip).and_then(|(track, c)| Some((track, c.card.as_ref()?, track.card_run(c)?)));
            let Some((track, card, run)) = found else { return refuse(format!("clip {} isn't a card", clip.0)) };
            // A card that was split is still one card.
            let run = &track.clips[run];
            let (from, to) = (run[0].start.as_secs_f64(), run[run.len() - 1].end().as_secs_f64());
            match self.beats(&project, &change.of(card.clone()), p.timing.unwrap_or_default(), p.beats.as_deref(), from, to) {
                Ok((said, note)) => {
                    change.beats = Some(said.beats);
                    timing = Some(note);
                }
                Err(why) => return refuse(why),
            }
            clips = run.iter().map(|c| c.id).collect();
        }
        let result = self.propose_edit(&context, None, p.label, "Change a card", Edit::SetCard { clips, change })?;
        Ok(match timing {
            Some(timing) => with(result, json!({ "partsComeOn": timing })),
            None => result,
        })
    }

    #[tool(description = "Propose adding a scene: a drawing you build and animate from layers of text, rectangles, ellipses, paths and still images, for what no card fits, such as a diagram, a timeline or a number counting. Use a card (add_card) where one fits. \
        The canvas: the frame's shorter side is 1000 units and 0, 0 is the middle, x right and y down, so a 16:9 frame goes from -889 to 889 across and -500 to 500 down, and a 9:16 one the other way round. Keep what matters 60 units or more from the edges, and on a tall frame 240 above the bottom. \
        Each layer's `keys` change its values over time, in seconds from the scene's start: {\"opacity\": [{\"at\": 0.2, \"value\": 0}, {\"at\": 0.7, \"value\": 1}]} fades it in. `drawn` from 0 to 1 has a line draw itself, and `number` counts what {n} in a text says. For a bar growing from its foot, change height, and y by half as much. A group moves the layers in it together: their places are from its middle. \
        Use the colours accent, ink and panel, so it matches the project's cards. Bring things on one after the other as they are talked about: get_transcript says when. The whole scene fades in and out by itself. \
        Then look at it with get_frames at a few times, the last included, and put right what the result says is wrong (`textOverTheEdge`, `changesAfterItEnds`), or what overlaps, runs off the frame or is too small with set_scene.")]
    fn add_scene(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<AddScene>) -> Result<CallToolResult, ErrorData> {
        let project = match self.staged(&context, &Where::short(p.short)) {
            Ok(project) => project,
            Err(why) => return refuse(why),
        };
        let (key, at, elsewhere) = match place_for(&project, p.script, p.cue, p.at) {
            Ok(place) => place,
            Err(why) => return refuse(why),
        };
        if !p.length.is_finite() || p.length <= 0.0 {
            return refuse("say how many seconds it shows for");
        }
        let scene = Scene { name: p.name, backdrop: p.backdrop, motion: p.motion.map(MotionParam::motion).unwrap_or_default(), layers: p.layers };
        if let Err(why) = scene.check() {
            return refuse(why);
        }
        let default = p.cue.map_or_else(|| "Add a scene".into(), |n| format!("Scene for cue {n}"));
        let notes = scene_notes(&project, &scene, p.length);
        let edit = Edit::AddScene { at, length: p.length, scene: Box::new(scene), cue: key };
        let result = self.propose_edit(&context, p.short, p.label, &default, edit)?;
        let clip = self.added(&context, &Where::short(p.short), &project);
        Ok(with(with(result, json!({ "clip": clip, "at": at, "length": p.length, "cueAlsoAt": elsewhere, "forNoCue": for_no_cue(&project, p.cue) })), notes))
    }

    #[tool(description = "Propose changing a scene: layers to draw anew or add, layers to take out, its backdrop, or how it fades. Give a changed layer whole, as get_scene has it. trim_clip changes how long it shows.")]
    fn set_scene(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<SetScene>) -> Result<CallToolResult, ErrorData> {
        let project = match self.staged(&context, &Where::Of(vec![p.clip])) {
            Ok(project) => project,
            Err(why) => return refuse(why),
        };
        let clip = ClipId(p.clip);
        let Some((now, length)) = project.clip(clip).and_then(|(_, c)| Some((c.scene.as_ref()?, c.duration.as_secs_f64()))) else {
            return refuse(format!("clip {} isn't a scene", p.clip));
        };
        let backdrop = if p.no_backdrop { Some(None) } else { p.backdrop.map(Some) };
        let change = SceneChange { name: p.name, motion: p.motion.map(MotionParam::motion), backdrop, remove: p.remove, put: p.put, layers: Vec::new() };
        let notes = match change.of(now) {
            Ok(scene) if scene == **now => return refuse("that is how the scene is already"),
            Ok(scene) => scene_notes(&project, &scene, length),
            Err(why) => return refuse(why),
        };
        let result = self.propose_edit(&context, None, p.label, "Change a scene", Edit::SetScene { clip, change: Box::new(change) })?;
        Ok(with(result, notes))
    }

    #[tool(description = "A scene in full, as it would be with your proposed changes applied: its layers with all their values, as add_scene takes them. Reading only.")]
    fn get_scene(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<GetScene>) -> Result<CallToolResult, ErrorData> {
        let project = match self.staged(&context, &Where::Of(vec![p.clip])) {
            Ok(project) => project,
            Err(why) => return refuse(why),
        };
        match project.clip(ClipId(p.clip)).and_then(|(_, c)| Some((c, c.scene.as_ref()?))) {
            Some((c, scene)) => ok(json!({ "start": secs(c.start), "end": secs(c.end()), "scene": scene })),
            None => refuse(format!("clip {} isn't a scene", p.clip)),
        }
    }

    #[tool(description = "Propose changing how cards look: their style, font, colours and corners. It is the project's look, shared by all its cards, so that they belong together; give clips only when one should stand apart. get_timeline shows it as cardLook in the settings.")]
    fn set_look(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<SetLook>) -> Result<CallToolResult, ErrorData> {
        if p.shared && p.clips.is_empty() {
            return refuse("say which clips are to look like the others again");
        }
        let color = |c: Option<String>| c.map(|c| c.parse()).transpose();
        let (accent, ink, panel) = match (color(p.accent), color(p.words), color(p.panel)) {
            (Ok(accent), Ok(ink), Ok(panel)) => (accent, ink, panel),
            (Err(why), ..) | (_, Err(why), _) | (.., Err(why)) => return refuse(why),
        };
        let style = p.style.map(|s| match s {
            CardStyleParam::Clean => CardStyle::Clean,
            CardStyleParam::Paper => CardStyle::Paper,
            CardStyleParam::Bold => CardStyle::Bold,
            CardStyleParam::Plain => CardStyle::Plain,
        });
        let change = CardLookChange { style, font: p.font, accent, ink, panel, corner: p.corner };
        if !p.shared && change == CardLookChange::default() {
            return refuse("say what to change about the look");
        }
        let clips = p.clips.into_iter().map(ClipId).collect();
        self.propose_edit(&context, None, p.label, "Change the look of cards", Edit::SetLook { clips, change, shared: p.shared })
    }

    #[tool(description = "Propose subtitles for everything said on the timeline, from the transcripts; or when there are some, bring them up to date after changes to the cut, leaving lines it didn't touch as they are. Make them once the cut is settled. Then read them with get_subtitles and put names and misheard words right with fix_subtitles.")]
    fn make_subtitles(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<MakeSubtitles>) -> Result<CallToolResult, ErrorData> {
        let project = match self.staged(&context, &Where::short(p.short)) {
            Ok(project) => project,
            Err(why) => return refuse(why),
        };
        let (found, pending) = self.heard_in(&project);
        if !pending.is_empty() {
            return refuse(format!("some of what is heard isn't transcribed. {}", pending.join("; ")));
        }
        let update = subtitles::update(&project, &found, p.start_again);
        if update.is_empty() {
            return refuse(if project.subtitles().is_some() { "the subtitles already match the cut" } else { "nothing is said on the timeline" });
        }
        let default = if project.subtitles().is_some() && !p.start_again { "Update the subtitles" } else { "Make subtitles" };
        self.propose_edit(&context, p.short, p.label, default, update.edit(p.start_again))
    }

    #[tool(description = "The subtitles as they would be with your proposed changes applied: each line's id, start and end in timeline seconds, and text. How they look is in get_timeline: set_title and set_picture, given any one line, change the look and place of them all.")]
    fn get_subtitles(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<GetSubtitles>) -> Result<CallToolResult, ErrorData> {
        let project = match self.staged(&context, &Where::short(p.short)) {
            Ok(project) => project,
            Err(why) => return refuse(why),
        };
        let Some((track, _)) = project.subtitles() else { return refuse("there are no subtitles yet; make_subtitles makes them") };
        let (from, to) = (p.from.unwrap_or(f64::MIN), p.to.unwrap_or(f64::MAX));
        let lines = track.clips.iter().filter(|c| c.end().as_secs_f64() > from && c.start.as_secs_f64() < to);
        ok(json!({ "lines": lines.map(|c| json!({
            "id": c.id.0,
            "start": secs(c.start),
            "end": secs(c.end()),
            "text": c.title.as_ref().map(|t| &t.text),
        })).collect::<Vec<_>>() }))
    }

    #[tool(description = "Propose changing what subtitles say, such as a name the transcript misheard. Give every line that needs it at once. The words stay right when make_subtitles brings the lines up to date later.")]
    fn fix_subtitles(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<FixSubtitles>) -> Result<CallToolResult, ErrorData> {
        let lines = p.lines.into_iter().map(|l| (ClipId(l.id), l.text)).collect();
        self.propose_edit(&context, None, p.label, "Fix subtitles", Edit::WordSubtitles { lines })
    }

    #[tool(description = "Propose colouring each word of the subtitles as it is said, in the accent colour of the project's look (see set_look), or stopping that. A tall timeline's subtitles start out with it on, others with it off: colourWords in get_timeline says.")]
    fn colour_words(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<ColourWords>) -> Result<CallToolResult, ErrorData> {
        let project = match self.staged(&context, &Where::short(p.short)) {
            Ok(project) => project,
            Err(why) => return refuse(why),
        };
        let Some(transcripts) = self.desk.transcripts() else { return refuse("transcripts aren't available") };
        match crate::subtitles::colour_words(&project, transcripts, p.on) {
            Ok(edit) => self.propose_edit(&context, p.short, p.label, if p.on { "Colour words as they are said" } else { "Stop colouring words" }, edit),
            Err(why) => refuse(why),
        }
    }

    #[tool(description = "Propose splitting a subtitle in two after some of its words.")]
    fn split_subtitle(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<SplitSubtitle>) -> Result<CallToolResult, ErrorData> {
        let project = match self.staged(&context, &Where::Of(vec![p.id])) {
            Ok(project) => project,
            Err(why) => return refuse(why),
        };
        let clip = ClipId(p.id);
        let at = self.desk.transcripts().and_then(|t| {
            let (found, _) = crate::subtitles::gather(&project, t);
            subtitles::split_time(&project, &found, project.clip(clip)?.1, p.words)
        });
        self.propose_edit(&context, None, p.label, "Split a subtitle", Edit::SplitSubtitle { clip, words: p.words, at })
    }

    #[tool(description = "Propose making one subtitle of two or more that follow each other. Keep lines to two rows.")]
    fn join_subtitles(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<JoinSubtitles>) -> Result<CallToolResult, ErrorData> {
        self.propose_edit(&context, None, p.label, "Join subtitles", Edit::JoinSubtitles { clips: p.ids.into_iter().map(ClipId).collect() })
    }

    #[tool(description = "Propose how clips come on at their start or go off at their end: a dissolve, a dip through a colour, a wipe, a push, or a plain cut. Between two clips that meet it runs either side of the cut, showing and playing a little of what was cut off each. Their sound fades along with it, on audio tracks too, which crossfades music. A clip with nothing beside it fades in from, or out to, what is below. Straight cuts suit most edits: keep transitions for changes of subject or time.")]
    fn set_transition(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<SetTransition>) -> Result<CallToolResult, ErrorData> {
        let kind = match p.kind {
            TransitionParam::Cut => None,
            TransitionParam::Dissolve => Some(TransitionKind::Dissolve),
            TransitionParam::Dip => Some(TransitionKind::Dip),
            TransitionParam::Wipe => Some(TransitionKind::Wipe),
            TransitionParam::Push => Some(TransitionKind::Push),
        };
        let direction = match p.direction {
            DirectionParam::Left => Direction::Left,
            DirectionParam::Right => Direction::Right,
            DirectionParam::Up => Direction::Up,
            DirectionParam::Down => Direction::Down,
        };
        let color = match p.color.map(|c| c.parse()).transpose() {
            Ok(color) => color,
            Err(why) => return refuse(why),
        };
        let edge = match p.edge {
            EdgeParam::Start => Edge::Start,
            EdgeParam::End => Edge::End,
        };
        let clips = p.clips.into_iter().map(ClipId).collect();
        let transition = kind.map(|kind| NewTransition { kind, length: p.length, direction, color });
        self.propose_edit(&context, None, p.label, "Change a transition", Edit::SetTransition { clips, edge, transition })
    }

    #[tool(description = "Propose playing clips faster, slower or backwards, voices at their own pitch. The same part of the media plays, so the clips get shorter or longer, and what follows moves along on every track. Name a clip's detached sound with it, so both change together. A speed of 0 in get_timeline is a freeze frame, which has none to change.")]
    fn set_speed(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<SetSpeed>) -> Result<CallToolResult, ErrorData> {
        let clips = p.clips.into_iter().map(ClipId).collect();
        self.propose_edit(&context, None, p.label, "Change speed", Edit::SetSpeed { clips, speed: p.speed, reverse: p.reverse, ripple: !p.keep_the_rest })
    }

    #[tool(description = "Propose holding one frame of a video on screen for a while, silently, before it plays on. Everything after moves along; music playing across it goes on.")]
    fn freeze_frame(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<FreezeFrame>) -> Result<CallToolResult, ErrorData> {
        self.propose_edit(&context, p.short, p.label, "Freeze frame", Edit::Freeze { at: p.at, length: p.length, clip: p.clip.map(ClipId) })
    }

    #[tool(description = "Propose renaming a track, muting its sound, hiding its picture, or having its sound drop by itself while other tracks are heard, as music does under speech. Only the user locks and unlocks tracks; what is on a locked track can't be changed.")]
    fn set_track(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<SetTrack>) -> Result<CallToolResult, ErrorData> {
        let edit = Edit::SetTrack { track: TrackId(p.track), name: p.name, muted: p.muted, hidden: p.hidden, locked: None, duck: p.duck };
        self.propose_edit(&context, None, p.label, "Change a track", edit)
    }

    #[tool(description = "Give your open changeset a title the user will see, e.g. \"Cut the silences\".")]
    fn name_changeset(&self, context: rmcp::service::RequestContext<rmcp::RoleServer>, Parameters(p): Parameters<NameChangeset>) -> Result<CallToolResult, ErrorData> {
        let caller = caller(&context);
        let mut result = ok(json!({ "title": p.title }));
        self.desk.with_session(&mut |session| {
            let place = match find_place(session, &caller, &Where::short(p.short)) {
                Ok(place) => place,
                Err(why) => {
                    result = refuse(why);
                    return Changed::Nothing;
                }
            };
            if let Ok(id) = place.changeset.map_or_else(|| session.open_changeset_on(place.on, &p.title, &caller.name), Ok) {
                let _ = session.rename_changeset(id, &p.title);
            }
            Changed::Changesets
        });
        result
    }
}

#[tool_handler]
impl ServerHandler for Tools {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("montague", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "Montague is a video editor. Read the timeline with get_timeline, what is said with get_transcript and search_transcript, quiet parts with find_silences, \
                 shots with find_shots, and look at the picture with get_frames. Write down what you see with describe_media, and \
                 check search_descriptions before looking again. \
                 For a cut from the user's script: read_script, say what each cue is with set_cues, then align_script to find every take of each sentence, \
                 choose one per sentence (check doubtful ones with get_frames), and assemble them. \
                 Screen and asset cues leave placeholders: get_shot_list says what the user must supply, and fill_shot places the files they bring. \
                 Lay pictures over others with place_on_top, and place, size and crop them with set_picture. \
                 Fix or match shots' colours with set_colour. \
                 Make a card for each of a script's text and card cues with add_card, giving the cue's number: list_templates says what cards there are, and set_look how they all look. \
                 Draw an illustration cue with add_scene, when it can be made of text, shapes and the project's still images; what needs a map, a photo or a recording is the user's to supply. \
                 Put other words on screen with add_title. \
                 Subtitle what is said with make_subtitles once the cut is settled, and correct misheard words with fix_subtitles. \
                 Soften a change of subject with set_transition. \
                 For shorts, vertical videos made from the best moments of the full one: read what is said, choose moments that make sense alone, propose each with make_short, \
                 and show the right part of the picture with set_framing. list_shorts lists them, and `short` says which one a tool is for. \
                 For thumbnails, look at several frames, propose two or three different ones with make_thumbnail, and check how each looks small. \
                 Changes you ask for are proposals: they go into your changeset, which the user reviews and applies in \
                 Montague. Prefer cut_media_ranges for removing material, since media time stays right as the timeline changes.",
            )
    }
}
