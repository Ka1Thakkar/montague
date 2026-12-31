//! The timeline's picture: for each frame at the project's frame rate, the
//! video clips at that time that can be seen, each mapped into its media and
//! decoded through a [`FrameSource`] of its own (and its frame cache). Clips
//! hidden behind one that fills the frame aren't decoded. Gaps are black.
//! Media at a different frame rate is shown frame-on-screen style: each
//! timeline frame shows the media frame covering its time.

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use super::backdrop;
use super::cursor::{self, Art, Arts, What};
use super::ground;
use super::cutout::{self, Cut as CutOutOf};
use super::decode::{self, Error};
use super::frames::{FrameSource, Prepared, ready_bytes};
use super::cards::{self, Laid, Pose};
use super::scenes::{self, LaidScene, ScenePose};
use super::titles::{self, Drawn, Lit};
use super::lut::Cube;
use crate::index::subject;
use super::{Edge, Effect, Hole, Layer, Look, Picture, Trying, VideoFrame};
use crate::project::{Card, CardLook, Clip, ClipId, Color, Crop, CutOut, Direction, Ground, MediaId, OnScreen, Passage, Placement, Project, Rate, Scene, Speed, Time, Title, TrackKind, TransitionKind, zoom};
use crate::screen::pointer::Pointer;

/// Media files kept open at once, unless more are on screen together. Each
/// holds a decoder and a frame cache.
const MAX_OPEN_SOURCES: usize = 4;

/// Decoded still pictures kept, unless more are on screen together. A large
/// photo is tens of megabytes.
const MAX_STILLS: usize = 8;

/// Memory for drawn titles, unless those on screen together need more. One
/// line of words in 4K is a few megabytes, and a card tens of them.
const TITLE_BYTES: usize = 256 << 20;

/// How far ahead playback looks for the next cut, to open and position the
/// incoming clips' media before it is needed, seconds.
const PREPARE_AHEAD_SECS: f64 = 1.0;

/// Blends of two colours kept.
const MAX_BLENDS: usize = 8;

/// How far a shadow takes to fade, and how far below its picture it is, as
/// parts of the picture's height.
const SHADOW_BLUR: f64 = 0.1;
const SHADOW_DROP: f64 = 0.02;

/// How long the ring where the pointer clicked is there, seconds, and how
/// large it is at first and in the end, points.
const RING_SECS: f64 = 0.55;
const RING_SIZE: (f64, f64) = (4.0, 17.0);
/// How solid it is at first.
const RING_SOLID: f64 = 0.8;
/// How long the pointer rests before it goes, and how long it takes to go and
/// to be back before it moves, seconds.
const REST: f64 = 1.5;
const REST_FADE: f64 = 0.3;

/// Picks the file to decode for a media file, such as its proxy. `None`
/// decodes the file itself.
pub type MediaPaths = Arc<dyn Fn(&Path) -> Option<PathBuf> + Send + Sync>;

/// One timeline frame, ready to show.
pub struct Shown {
    pub picture: Arc<Picture>,
    /// Timeline time, seconds.
    pub time: f64,
    pub exact: bool,
    /// Frames decoded to produce it; 0 when it all came from caches.
    pub decoded: u32,
    pub cached: bool,
    /// It starts a clip that was opened and positioned ahead of time.
    pub prepared: bool,
}

/// An open media file.
struct Source {
    media: MediaId,
    /// The file it decodes.
    path: PathBuf,
    /// The clip that last used it. Two clips on screen together never share
    /// one, even of the same file: each is at a place of its own in it.
    clip: ClipId,
    /// When it was last used.
    used: u64,
    frames: FrameSource,
}

/// A clip as it is to be drawn: where it is placed, unless a transition is
/// moving or fading it, and what else that does to it.
struct Shot {
    clip: Clip,
    placement: Placement,
    effect: Effect,
    /// For a card or a scene, where it is in coming on and going off.
    on: Option<OnScreen>,
}

/// A clip on screen, played on from where it is.
struct Playing {
    clip: ClipId,
    /// The media frame on screen, and the next one decoded but not yet due.
    frame: Arc<VideoFrame>,
    ahead: Option<Arc<VideoFrame>>,
    ended: bool,
}

/// A clip's frame, and how it was come by.
struct Got {
    playing: Playing,
    exact: bool,
    decoded: u32,
    cached: bool,
    prepared: bool,
}

/// What is known of a file's picture once a frame of it has been seen.
#[derive(Clone, Copy)]
struct Shape {
    aspect: f64,
    solid: bool,
}

/// A title as it was drawn, and what for.
struct Kept {
    title: Title,
    /// The word being said, when that has a colour.
    lit: Option<Lit>,
    density: f64,
    drawn: Arc<Drawn>,
}

/// A card laid out, what for, and as it was last drawn.
struct KeptCard {
    card: Card,
    /// How the project's cards looked.
    look: CardLook,
    /// When its parts came on.
    beats: Vec<Option<f64>>,
    laid: Arc<Laid>,
    last: Option<(Pose, f64, Arc<VideoFrame>)>,
}

/// A scene made ready, what for, and as it was last drawn.
struct KeptScene {
    scene: Scene,
    look: CardLook,
    laid: Arc<LaidScene>,
    last: Option<(ScenePose, f64, Arc<VideoFrame>)>,
}

/// A LUT, and when its file was last written.
struct ReadLut {
    lut: Arc<Cube>,
    written: Option<SystemTime>,
}

pub struct TimelineVideo {
    project: Arc<Project>,
    /// The [`titles::fonts_version`] it is drawn with.
    fonts: u64,
    rate: Rate,
    aspect: f64,
    sources: Vec<Source>,
    /// Still pictures, kept once decoded.
    stills: HashMap<MediaId, (PathBuf, Arc<VideoFrame>)>,
    titles: HashMap<ClipId, Kept>,
    cards: HashMap<ClipId, KeptCard>,
    scenes: HashMap<ClipId, KeptScene>,
    /// When the parts of the cards that have beats come on (see
    /// [`Project::beat_times`]).
    beats: HashMap<ClipId, Vec<Option<f64>>>,
    /// When the words of the subtitles are said (see
    /// [`Project::words_said`]), when they are coloured as they are.
    said: HashMap<ClipId, Vec<(Time, Range<usize>)>>,
    /// The blurred copies last put behind clips, and the frames they are of.
    backdrops: HashMap<ClipId, (Arc<VideoFrame>, Arc<VideoFrame>)>,
    /// The clips whose subjects are cut out, as last made: the frame and how,
    /// and what came of it, `None` with nothing in it to cut out.
    cut_outs: HashMap<ClipId, (Arc<VideoFrame>, CutOut, Option<CutOutOf>)>,
    /// Where the pointer went in the recordings zoomed in on so far; `None`
    /// for a file that doesn't say.
    trails: HashMap<MediaId, Option<Pointer>>,
    /// The pointer as it was drawn.
    arts: Arts,
    /// The blends last set behind clips, by their colours.
    blends: Vec<((Color, Color), Arc<VideoFrame>)>,
    /// What shadows are drawn with.
    shade: Arc<VideoFrame>,
    shapes: HashMap<MediaId, Shape>,
    paths: Option<MediaPaths>,
    tick: u64,
    playing: Vec<Playing>,
    /// Index of the timeline frame last shown.
    index: Option<i64>,
    /// Something being tried on a clip, not (yet) the project's.
    tried: Option<(ClipId, Trying)>,
    /// The LUTs used so far; `None` for one that can't be read.
    luts: HashMap<PathBuf, Option<ReadLut>>,
    preparer: Preparer,
    /// The clips last asked of the preparer.
    wanted: Vec<Cut>,
}

/// A clip coming on screen in playback: the timeline frame where it does,
/// and where in its media that frame is. The whole clip is part of it, so an
/// edit to the clip makes an earlier preparation not match.
#[derive(Clone, Debug, PartialEq)]
struct Cut {
    index: i64,
    clip: Clip,
    path: PathBuf,
    source_time: f64,
    still: bool,
    /// The timeline's size, for drawing a title or a card.
    frame: (u32, u32),
    /// How the project's cards look.
    look: CardLook,
    /// When the parts of a card come on.
    beats: Vec<Option<f64>>,
    /// The word of a subtitle being said.
    lit: Option<Lit>,
    /// The files of a scene's pictures.
    pictures: Vec<(MediaId, PathBuf)>,
}

enum Ready {
    Video(Prepared),
    Still(Arc<VideoFrame>),
    Title(Arc<Drawn>),
    /// Laid out, and its photo if it has one that isn't kept yet.
    Card(Arc<Laid>, Option<Arc<VideoFrame>>),
    Scene(Arc<LaidScene>),
}

/// A thread that opens and positions upcoming clips. Only the latest request
/// matters: a newer one cancels the one in progress.
struct Preparer {
    requests: Sender<Vec<Cut>>,
    latest: Arc<AtomicU64>,
    ready: Arc<Mutex<Vec<(Cut, Ready)>>>,
}

impl Preparer {
    fn new() -> Self {
        let (requests, rx) = mpsc::channel::<Vec<Cut>>();
        let latest = Arc::new(AtomicU64::new(0));
        let ready = Arc::new(Mutex::new(Vec::new()));
        let (latest_t, ready_t) = (latest.clone(), ready.clone());
        std::thread::Builder::new()
            .name("montague-prepare".into())
            .spawn(move || {
                // Ends when the TimelineVideo (and its sender) is dropped.
                while let Ok(mut cuts) = rx.recv() {
                    while let Ok(newer) = rx.try_recv() {
                        cuts = newer;
                    }
                    let mine = latest_t.load(Ordering::Acquire);
                    let cancelled = || latest_t.load(Ordering::Acquire) != mine;
                    // Whatever an earlier request left wasn't used.
                    ready_t.lock().unwrap_or_else(|e| e.into_inner()).clear();
                    for cut in cuts {
                        let made = if let Some(title) = &cut.clip.title {
                            Some(Ready::Title(Arc::new(titles::draw_lit(title, cut.frame, titles::density(cut.clip.placement.scale), cut.lit.as_ref()))))
                        } else if let Some(card) = &cut.clip.card {
                            let photo = (!cut.path.as_os_str().is_empty()).then(|| decode::still(&cut.path).ok().map(Arc::new)).flatten();
                            Some(Ready::Card(Arc::new(cards::lay_out_timed(card, &cut.look, &cut.beats, cut.frame)), photo))
                        } else if let Some(scene) = &cut.clip.scene {
                            let pictures: Option<HashMap<_, _>> = cut.pictures.iter().map(|(id, path)| Some((*id, Arc::new(decode::still(path).ok()?)))).collect();
                            pictures.map(|pictures| Ready::Scene(Arc::new(scenes::lay_out(scene, &cut.look, &pictures, cut.frame))))
                        } else if cut.still {
                            decode::still(&cut.path).ok().map(|f| {
                                // Finding the subject is the slow part, and is remembered.
                                if cut.clip.cut_out.is_some() {
                                    let _ = subject::mask(&f);
                                }
                                Ready::Still(Arc::new(f))
                            })
                        } else {
                            Prepared::open(&cut.path, cut.source_time, &cancelled).ok().flatten().map(Ready::Video)
                        };
                        if cancelled() {
                            break;
                        }
                        if let Some(made) = made {
                            ready_t.lock().unwrap_or_else(|e| e.into_inner()).push((cut, made));
                        }
                    }
                }
            })
            .expect("spawn the clip preparer");
        Self { requests, latest, ready }
    }

    fn request(&self, cuts: Vec<Cut>) {
        self.latest.fetch_add(1, Ordering::AcqRel);
        let _ = self.requests.send(cuts);
    }

    /// The prepared media for `cut`, if it is ready.
    fn take(&self, cut: &Cut) -> Option<Ready> {
        let mut ready = self.ready.lock().unwrap_or_else(|e| e.into_inner());
        let i = ready.iter().position(|(c, _)| c == cut)?;
        Some(ready.swap_remove(i).1)
    }
}

impl TimelineVideo {
    /// Decodes the media files themselves.
    pub fn new(project: Arc<Project>) -> Self {
        Self::reusing(project, None, None)
    }

    /// Plays `project`, decoding the files `paths` picks, and keeping
    /// `previous`'s open media (and their frame caches) that it still uses,
    /// so an edit doesn't re-decode what is on screen.
    pub fn reusing(project: Arc<Project>, previous: Option<TimelineVideo>, paths: Option<MediaPaths>) -> Self {
        let rate = project.settings.rate;
        let aspect = f64::from(project.settings.width) / f64::from(project.settings.height);
        let (mut sources, mut stills, mut drawn, mut shapes) = (Vec::new(), HashMap::new(), HashMap::new(), HashMap::new());
        let (mut preparer, mut luts, mut laid, mut scenes) = (None, HashMap::new(), HashMap::new(), HashMap::new());
        let (mut cut_outs, mut trails, mut blends, mut shade, mut arts) = (HashMap::new(), HashMap::new(), Vec::new(), None, Arts::default());
        if let Some(previous) = previous {
            // What was drawn with other fonts is drawn again.
            let same_fonts = previous.fonts == titles::fonts_version();
            preparer = same_fonts.then_some(previous.preparer);
            luts = previous.luts;
            // Checked against the frame and the clip when used.
            cut_outs = previous.cut_outs;
            // One that couldn't be read may be there now, and another may
            // have been written again.
            luts.retain(|path, lut| lut.as_ref().is_some_and(|l| l.written == written_at(path)));
            let same_file = |id: MediaId, path: &Path| project.media.get(&id).is_some_and(|m| decode_path(paths.as_ref(), &m.path) == path);
            sources = previous.sources;
            sources.retain(|s| same_file(s.media, &s.path));
            stills = previous.stills;
            stills.retain(|id, (path, _)| same_file(*id, path));
            // They are drawn for a size of timeline, and checked against
            // the clip's title when used.
            if same_fonts && frame_size(&previous.project) == frame_size(&project) {
                drawn = previous.titles;
                drawn.retain(|id, _| project.clip(*id).is_some());
                laid = previous.cards;
                // A scene's pictures are part of it, and may be from another
                // file now.
                let same = |id: MediaId| project.media.get(&id).map(|m| &m.path) == previous.project.media.get(&id).map(|m| &m.path);
                scenes = previous.scenes;
                scenes.retain(|_, kept: &mut KeptScene| kept.scene.pictures().all(same));
            }
            blends = previous.blends;
            arts = previous.arts;
            shade = Some(previous.shade);
            // A proxy has the shape of the file it stands for.
            shapes = previous.shapes;
            let path = |p: &Project, id: &MediaId| p.media.get(id).map(|m| m.path.clone());
            let same = |id: &MediaId| path(&project, id).is_some_and(|now| path(&previous.project, id) == Some(now));
            shapes.retain(|id, _| same(id));
            // One that wasn't there may be now.
            trails = previous.trails;
            trails.retain(|id, trail: &mut Option<Pointer>| trail.is_some() && same(id));
        }
        let timed = |c: &&Clip| c.card.as_ref().is_some_and(|card| !card.beats.is_empty());
        let beats = project.tracks.iter().flat_map(|t| t.clips.iter().filter(timed).map(|c| (c.id, project.beat_times(t, c)))).collect();
        let coloured = project.subtitles().filter(|(t, look)| look.colour_words && !t.hidden);
        let said = coloured.into_iter().flat_map(|(t, _)| &t.clips).map(|c| (c.id, project.words_said(c))).collect();
        Self {
            project,
            fonts: titles::fonts_version(),
            rate,
            aspect,
            sources,
            stills,
            titles: drawn,
            cards: laid,
            scenes,
            beats,
            said,
            backdrops: HashMap::new(),
            cut_outs,
            trails,
            arts,
            blends,
            shade: shade.unwrap_or_else(|| Arc::new(VideoFrame::black(1.0))),
            shapes,
            paths,
            tick: 0,
            playing: Vec::new(),
            index: None,
            tried: None,
            luts,
            preparer: preparer.unwrap_or_else(Preparer::new),
            wanted: Vec::new(),
        }
    }

    pub fn project(&self) -> &Arc<Project> {
        &self.project
    }

    pub fn frame_duration(&self) -> f64 {
        self.rate.frame().as_secs_f64()
    }

    pub fn duration(&self) -> f64 {
        self.project.duration().as_secs_f64()
    }

    /// Draws a clip as if it were like this, from the next frame on.
    pub fn try_on(&mut self, tried: Option<(ClipId, Trying)>) {
        self.tried = tried;
    }

    fn look(&mut self, clip: &Clip) -> Look {
        let grade = clip.grade.clone();
        let lut = grade.lut.as_ref().filter(|l| l.amount > 0.0).and_then(|l| {
            if let Some(known) = self.luts.get(&l.path) {
                return known.as_ref().map(|l| l.lut.clone());
            }
            let written = written_at(&l.path);
            let lut = Cube::load(&l.path).map_err(|e| eprintln!("[preview] {e}")).ok();
            self.luts.insert(l.path.clone(), lut.clone().map(|lut| ReadLut { lut, written }));
            lut
        });
        Look { grade, lut }
    }

    /// The clips to draw at `t`, from the tracks that aren't hidden, top to
    /// bottom, leaving out any too see-through to matter.
    fn shots_at(&self, t: Time) -> Vec<Shot> {
        // The middle of the frame, so a transition is as far from its start
        // on its first frame as it is from its end on its last.
        let middle = t + Time(self.rate.frame().0 / 2);
        self.project
            .tracks
            .iter()
            .filter(|tr| tr.kind == TrackKind::Video && !tr.hidden)
            .flat_map(|tr| {
                let mut shots: Vec<(Shot, Option<Passage>)> = tr
                    .showing_at(t)
                    .into_iter()
                    .map(|(c, passage)| {
                        let c = &c.posed(t);
                        let clip = match &self.tried {
                            Some((id, Trying::Placement(p))) if *id == c.id => Clip { placement: *p, ..c.clone() },
                            Some((id, Trying::Grade(g))) if *id == c.id => Clip { grade: g.clone(), ..c.clone() },
                            Some((id, Trying::Zooms(z))) if *id == c.id => Clip { zooms: z.clone(), ..c.clone() },
                            Some((id, Trying::Mount(m))) if *id == c.id => Clip { mount: Some(*m), ..c.clone() },
                            Some((id, Trying::Cursor(cursor))) if *id == c.id => Clip { cursor: *cursor, ..c.clone() },
                            _ => c.clone(),
                        };
                        (Shot { placement: clip.placement, on: tr.on_screen(&clip, middle), clip, effect: Effect::default() }, passage)
                    })
                    .collect();
                if let [(new, Some(p)), (old, Some(_))] = &mut shots[..]
                    && p.transition.kind == TransitionKind::Dissolve
                {
                    // Where one hides the other, only the one in front fades:
                    // with both half see-through, what is below would show.
                    let on = p.progress(middle);
                    if self.hides(new, old) {
                        new.placement.opacity *= on;
                    } else if self.hides(old, new) {
                        old.placement.opacity *= 1.0 - on;
                        shots.swap(0, 1);
                    } else {
                        new.placement.opacity *= on;
                        old.placement.opacity *= 1.0 - on;
                    }
                } else {
                    for (shot, passage) in &mut shots {
                        if let Some(p) = passage {
                            pass(shot, p, p.progress(middle));
                        }
                    }
                }
                shots.into_iter().map(|(shot, _)| shot)
            })
            .filter(|s| s.placement.opacity > 0.0)
            .collect()
    }

    /// What is known of the shape of `clip`'s picture before decoding it.
    fn shape(&self, clip: &Clip) -> Shape {
        if let Some(title) = &clip.title {
            return Shape { aspect: self.aspect, solid: title.solid() };
        }
        // See-through as it comes and goes, so what is below is kept going.
        if clip.card.is_some() || clip.scene.is_some() {
            return Shape { aspect: self.aspect, solid: false };
        }
        let imported = || self.project.media.get(&clip.media).and_then(|m| m.aspect).map(|aspect| Shape { aspect, solid: true });
        let shape = self.shapes.get(&clip.media).copied().or_else(imported).unwrap_or(Shape { aspect: self.aspect, solid: true });
        Shape { solid: shape.solid && self.project.cut_out(clip).is_none(), ..shape }
    }

    /// Whether nothing of `below` can be seen past `above`.
    fn hides(&self, above: &Shot, below: &Shot) -> bool {
        let (a, b) = (self.shape(&above.clip), self.shape(&below.clip));
        let alike = a.solid && above.placement.opacity >= 1.0 && above.placement == below.placement && above.clip.mount == below.clip.mount && above.clip.zooms.is_empty() && below.clip.zooms.is_empty() && (a.aspect - b.aspect).abs() < 0.01;
        alike || self.likely_covers(above)
    }

    /// Whether `shot` fills the frame, as far as is known before decoding it.
    fn likely_covers(&self, shot: &Shot) -> bool {
        let shape = self.shape(&shot.clip);
        // With a copy behind it, unless a transition is pushing it across.
        let still = (shot.placement.x, shot.placement.y) == (shot.clip.placement.x, shot.clip.placement.y);
        let whole = still && shot.placement.opacity >= 1.0;
        let ground = match shot.clip.mount.map(|m| m.ground) {
            None | Some(Ground::None) => false,
            Some(Ground::Blend { .. }) => true,
            Some(Ground::Picture { media }) => self.shapes.get(&media).is_none_or(|s| s.solid),
        };
        // One that fills the frame still does when it is zoomed in on.
        let covers = shot.clip.mount.is_none() && shot.placement.covers(shape.aspect, self.aspect);
        shot.effect.window.is_none() && ((ground && whole) || (shape.solid && ((shot.placement.backdrop && whole) || covers)))
    }

    /// The clips at `t` likely to be seen, top to bottom.
    fn seen_at(&self, t: Time) -> Vec<Clip> {
        let mut shots = self.shots_at(t);
        if let Some(i) = shots.iter().position(|s| self.likely_covers(s)) {
            shots.truncate(i + 1);
        }
        shots.into_iter().map(|s| s.clip).collect()
    }

    /// Where in its media `clip` is at `t`, seconds. A transition can want
    /// more of it than there is: then it waits on the first or last frame.
    fn source_time(&self, clip: &Clip, t: Time) -> f64 {
        // Backwards, the frame ending where this one would start.
        let at = if clip.speed.reversed() { clip.media_at(t + self.rate.frame()) } else { clip.media_at(t) };
        let at = if clip.speed.reversed() && t < clip.end() { at.max(clip.source_in) } else { at };
        let inside = clip.start <= t && t < clip.end();
        match self.project.media.get(&clip.media) {
            Some(media) if !inside => at.min(media.duration - self.rate.frame()).max(Time::ZERO).as_secs_f64(),
            _ => at.as_secs_f64(),
        }
    }

    /// The file `clip` is decoded from; none for a title or a card, but for
    /// a photo card's photo.
    fn path_of(&self, clip: &Clip) -> Result<PathBuf, Error> {
        match clip.photo() {
            None if clip.is_drawn() => Ok(PathBuf::new()),
            photo => self.file(photo.unwrap_or(clip.media)),
        }
    }

    fn file(&self, media: MediaId) -> Result<PathBuf, Error> {
        let original = &self.project.media.get(&media).ok_or(Error::StreamNotFound)?.path;
        Ok(decode_path(self.paths.as_ref(), original))
    }

    /// Whether the frame at timeline time `t` (seconds) comes in part from
    /// files other than its media files, such as proxies.
    pub fn substituted_at(&self, t: f64) -> bool {
        let Some(paths) = &self.paths else { return false };
        let t = Time::from_frames(Time::from_secs_f64(t + 1e-6).frames(self.rate), self.rate);
        self.seen_at(t).iter().filter_map(|c| self.project.media.get(&c.media)).any(|m| paths(&m.path).is_some())
    }

    /// Closes the least recently used media, other than those of the clips
    /// `on_screen`, until there is room for one more.
    fn make_room(&mut self, on_screen: &[ClipId]) {
        while self.sources.len() >= MAX_OPEN_SOURCES {
            let free = self.sources.iter().enumerate().filter(|(_, s)| !on_screen.contains(&s.clip));
            let Some((oldest, _)) = free.min_by_key(|(_, s)| s.used) else { return };
            self.sources.swap_remove(oldest);
        }
    }

    /// The open media for `clip`: the one it used before, else one no clip
    /// `on_screen` is using, else newly opened.
    fn source(&mut self, clip: &Clip, on_screen: &[ClipId]) -> Result<&mut FrameSource, Error> {
        self.tick += 1;
        let own = |s: &Source| s.media == clip.media && s.clip == clip.id;
        let free = |s: &Source| s.media == clip.media && !on_screen.contains(&s.clip);
        let i = match self.sources.iter().position(own).or_else(|| self.sources.iter().position(free)) {
            Some(i) => i,
            None => {
                self.make_room(on_screen);
                let path = self.path_of(clip)?;
                let (frames, _) = FrameSource::open(&path)?;
                self.sources.push(Source { media: clip.media, path, clip: clip.id, used: 0, frames });
                self.sources.len() - 1
            }
        };
        let source = &mut self.sources[i];
        source.clip = clip.id;
        source.used = self.tick;
        Ok(&mut source.frames)
    }

    /// Shows the frame at timeline time `t` (seconds).
    pub fn seek(&mut self, t: f64, cancelled: &dyn Fn() -> bool) -> Result<Option<Shown>, Error> {
        // The last frame starting before the end, partial frames included.
        let duration = self.project.duration();
        let last = if duration > Time::ZERO { (duration - Time(1)).frames(self.rate) } else { 0 };
        let index = Time::from_secs_f64(t.max(0.0)).frames(self.rate).min(last);
        self.playing.clear();
        self.frame_at(index, false, cancelled).map(Some)
    }

    /// The next timeline frame for playback, or `None` at the end. Frames
    /// before `drop_before` (seconds) are skipped to catch up with the clock.
    pub fn next(&mut self, drop_before: Option<f64>) -> Result<Option<Shown>, Error> {
        let mut index = self.index.map_or(0, |i| i + 1);
        if let Some(t) = drop_before {
            index = index.max(Time::from_secs_f64(t).frames(self.rate));
        }
        if Time::from_frames(index, self.rate) >= self.project.duration() {
            return Ok(None);
        }
        let shown = self.frame_at(index, true, &|| false)?;
        self.prepare_next_cut(index);
        Ok(Some(shown))
    }

    /// The clips that come on screen at the first cut within
    /// [`PREPARE_AHEAD_SECS`] after timeline frame `index`.
    fn next_cut(&self, index: i64) -> Vec<Cut> {
        let frame = self.rate.frame();
        let now = Time::from_frames(index, self.rate);
        let horizon = now + Time::from_secs_f64(PREPARE_AHEAD_SECS);
        // Where the picture can change: any video clip's start or end.
        let mut edges: Vec<Time> = self
            .project
            .tracks
            .iter()
            .filter(|t| t.kind == TrackKind::Video && !t.hidden)
            .flat_map(|t| (0..t.clips.len()).flat_map(|i| <[Time; 2]>::from(t.shown(i))))
            .filter(|&e| e > now && e <= horizon)
            .collect();
        edges.sort();
        edges.dedup();
        for edge in edges {
            // The first timeline frame at or after the edge.
            let at = (edge.0 + frame.0 - 1).div_euclid(frame.0);
            let t = Time::from_frames(at, self.rate);
            let mut coming = self.seen_at(t);
            coming.retain(|c| !self.playing.iter().any(|p| p.clip == c.id) && !self.stills.contains_key(&c.media) && self.kept_title(c, self.lit(c, t).as_ref()).is_none() && self.kept_card(c).is_none() && self.kept_scene(c).is_none());
            if coming.is_empty() {
                continue;
            }
            return coming
                .into_iter()
                .filter_map(|clip| {
                    let kept = clip.photo().is_some_and(|p| self.stills.contains_key(&p));
                    let path = if kept { PathBuf::new() } else { self.path_of(&clip).ok()? };
                    let source_time = self.source_time(&clip, t);
                    let pictures = clip.scene.iter().flat_map(|s| s.pictures()).map(|p| Some((p, self.file(p).ok()?))).collect::<Option<_>>()?;
                    Some(Cut { pictures, index: at, still: self.project.is_still(&clip), beats: self.beats_of(clip.id).to_vec(), lit: self.lit(&clip, t), clip, path, source_time, frame: frame_size(&self.project), look: self.project.look.clone() })
                })
                .collect();
        }
        Vec::new()
    }

    fn prepare_next_cut(&mut self, index: i64) {
        let cuts = self.next_cut(index);
        if !cuts.is_empty() && self.wanted != cuts {
            self.preparer.request(cuts.clone());
            self.wanted = cuts;
        }
    }

    fn frame_at(&mut self, index: i64, playback: bool, cancelled: &dyn Fn() -> bool) -> Result<Shown, Error> {
        let t = Time::from_frames(index, self.rate);
        self.index = Some(index);
        let shots = self.shots_at(t);
        let clips: Vec<Clip> = shots.iter().map(|s| s.clip.clone()).collect();
        let on_screen: Vec<ClipId> = clips.iter().map(|c| c.id).collect();
        let mut before = std::mem::take(&mut self.playing);
        let mut layers = Vec::new();
        let (mut exact, mut decoded, mut cached, mut prepared) = (true, 0, true, false);
        // From the top, down to the first that fills the frame.
        for shot in &shots {
            let clip = &shot.clip;
            let was = before.iter().position(|p| p.clip == clip.id).map(|i| before.swap_remove(i));
            let mut own_size = None;
            let mut placement = shot.placement;
            let mut photo = None;
            let got = if let Some(title) = &clip.title {
                let (got, size) = self.title_frame(clip, title, index, &clips);
                own_size = Some(size);
                got
            } else if let (Some(card), Some(on)) = (&clip.card, shot.on) {
                let (got, laid) = self.card_frame(clip, card, on, index, &clips)?;
                if let Some(media) = card.picture {
                    let frame = self.still(media, None, &clips)?;
                    photo = Some((laid.photo(on, placement, frame.display_aspect), frame));
                }
                own_size = Some(laid.size());
                // Moving a card moves it from its own place.
                let place = laid.place();
                placement = Placement { x: placement.x + place.x, y: placement.y + place.y, ..placement };
                got
            } else if let (Some(scene), Some(on)) = (&clip.scene, shot.on) {
                own_size = Some((1.0, 1.0));
                self.scene_frame(clip, scene, on, index, &clips)?
            } else if self.project.is_still(clip) {
                self.still_frame(clip, index, &clips)?
            } else {
                match was {
                    Some(playing) if playback && !clip.speed.reversed() => self.play_on(clip, t, playing, &on_screen)?,
                    _ => match self.start(clip, index, playback, &on_screen, cancelled)? {
                        Some(got) => got,
                        None => continue,
                    },
                }
            };
            exact &= got.exact;
            decoded += got.decoded;
            cached &= got.cached;
            prepared |= got.prepared;
            let frame = got.playing.frame.clone();
            self.playing.push(got.playing);
            if !clip.is_drawn() {
                self.shapes.insert(clip.media, Shape { aspect: frame.display_aspect, solid: frame.alpha.is_none() });
            }
            let look = self.look(clip);
            let how = self.project.cut_out(clip).copied();
            let (mut edge, mut ground) = (None, Vec::new());
            if own_size.is_none() {
                (placement, edge, ground) = self.staged(shot, &frame, t, how.is_some(), &clips)?;
                // With only its subject left, there is nothing to point at.
                if how.is_none() {
                    layers.extend(self.pointer_over(shot, frame.display_aspect, placement, t));
                }
            }
            if let Some(how) = how {
                if let Some(cut) = self.cut_out(clip.id, &frame, how) {
                    layers.push(Layer { frame: cut.frame, placement, own_size, look, effect: shot.effect, edge });
                    layers.extend(cut.line.map(|frame| Layer { frame, placement, own_size, look: Look::default(), effect: shot.effect, edge }));
                }
                layers.extend(ground);
                if self.likely_covers(shot) {
                    break;
                }
                continue;
            }
            let behind = if own_size.is_none() && !clip.mount.is_some_and(|m| m.ground != Ground::None) { self.behind(shot, placement, &frame, &look) } else { Vec::new() };
            layers.push(Layer { frame, placement, own_size, look, effect: shot.effect, edge });
            layers.extend(ground);
            layers.extend(behind);
            // Below what its card says.
            if let Some((placement, frame)) = photo {
                layers.push(Layer { frame, placement, own_size: None, look: Look::default(), effect: shot.effect, edge: None });
            }
            // Now known for sure.
            if self.likely_covers(shot) {
                break;
            }
        }
        self.backdrops.retain(|id, _| on_screen.contains(id));
        self.cut_outs.retain(|id, _| on_screen.contains(id));
        layers.reverse();
        let picture = Arc::new(Picture { layers, aspect: self.aspect });
        Ok(Shown { picture, time: t.as_secs_f64(), exact, decoded, cached, prepared })
    }

    /// `frame` of `clip` with its subject cut out; `None` when there is none.
    /// Where it can't be done, all of it shows.
    fn cut_out(&mut self, clip: ClipId, frame: &Arc<VideoFrame>, how: CutOut) -> Option<CutOutOf> {
        if let Some((of, by, made)) = self.cut_outs.get(&clip)
            && Arc::ptr_eq(of, frame)
            && *by == how
        {
            return made.clone();
        }
        let made = cutout::of(frame, &how).unwrap_or_else(|e| {
            eprintln!("[preview] {e}");
            Some(CutOutOf { frame: frame.clone(), line: None })
        });
        self.cut_outs.insert(clip, (frame.clone(), how, made.clone()));
        made
    }

    /// Where the pointer was in `media` at second `at` of it, with every small
    /// move smoothed away, if it says.
    fn pointer_at(&mut self, media: MediaId, at: f64) -> Option<(f64, f64)> {
        self.pointer(media)?.trail.at(at)
    }

    fn pointer(&mut self, media: MediaId) -> Option<&Pointer> {
        let path = &self.project.media.get(&media)?.path;
        self.trails.entry(media).or_insert_with(|| Pointer::of(path)).as_ref()
    }

    /// The pointer over `shot`'s picture, which is of the shape `picture` and
    /// drawn at `drawn`, and the rings of its clicks, top first. None for one
    /// that has the pointer in it, or isn't a recording.
    fn pointer_over(&mut self, shot: &Shot, picture: f64, drawn: Placement, t: Time) -> Vec<Layer> {
        let clip = &shot.clip;
        let how = clip.cursor;
        let (accent, aspect, tall) = (self.project.look.accent, self.aspect, f64::from(self.project.settings.height));
        if !how.shown {
            return Vec::new();
        }
        let Some(track) = self.pointer(clip.media).and_then(|p| p.drawn.as_ref()) else { return Vec::new() };
        let at = clip.media_at(t).as_secs_f64();
        // As long to watch at any speed.
        let speed = clip.speed.factor().abs();
        let speed = if speed == 0.0 { 1.0 } else { speed };
        let mut all: Vec<(What, (f64, f64), f64, f64)> = Vec::new();
        if let Some(seen) = track.at(at, how.smooth) {
            let gone = ((seen.rested / speed - REST) / REST_FADE).min((seen.rests / speed - REST_FADE) / REST_FADE);
            let solid = if how.hides { 1.0 - gone.clamp(0.0, 1.0) } else { 1.0 };
            all.push((What::Pointer(seen.shape), seen.at, 1.0, solid));
        }
        if how.clicks {
            all.extend(track.clicked(at, RING_SECS * speed).map(|(ago, place)| {
                let on = ago / speed / RING_SECS;
                // Fast at first.
                let radius = RING_SIZE.0 + (RING_SIZE.1 - RING_SIZE.0) * (1.0 - (1.0 - on).powi(2));
                (What::Ring(accent), place, radius / cursor::RING, RING_SOLID * (1.0 - on))
            }));
        }
        let point = track.point;
        let (w, h) = drawn.size(picture, aspect);
        let crop = drawn.crop;
        let (sin, cos) = drawn.rotation.to_radians().sin_cos();
        let inside = |(x, y): (f64, f64)| (crop.left..=1.0 - crop.right).contains(&x) && (crop.top..=1.0 - crop.bottom).contains(&y);
        all.retain(|(_, place, _, solid)| *solid > 0.0 && inside(*place));
        let layers = all.into_iter().map(|(what, place, grown, solid)| {
            // A point of the screen, in heights of the frame.
            let one = point * h * how.size * grown;
            let Art { frame, size, hot } = self.arts.get(what, one * tall);
            // From the picture's middle to the middle of the pointer's.
            let (x, y) = ((place.0 - 0.5) * w * aspect + (size.0 / 2.0 - hot.0) * one, (place.1 - 0.5) * h + (size.1 / 2.0 - hot.1) * one);
            let placement = Placement { x: drawn.x + (x * cos - y * sin) / aspect, y: drawn.y + x * sin + y * cos, scale: 1.0, rotation: drawn.rotation, opacity: drawn.opacity * solid, ..Placement::default() };
            Layer { frame, placement, own_size: Some((size.0 * one / aspect, size.1 * one)), look: Look::default(), effect: shot.effect, edge: None }
        });
        layers.collect()
    }

    /// Where `shot`'s picture, `frame`, is drawn at `t` once it is zoomed in
    /// on and set on its background, how its edge is, and what is drawn
    /// behind it, top first. One that is `cut` out has no edge of its own.
    fn staged(&mut self, shot: &Shot, frame: &Arc<VideoFrame>, t: Time, cut: bool, on_screen: &[Clip]) -> Result<(Placement, Option<Edge>, Vec<Layer>), Error> {
        let (clip, p, own) = (&shot.clip, shot.placement, shot.clip.placement);
        if clip.mount.is_none() && clip.zooms.is_empty() {
            return Ok((p, None, Vec::new()));
        }
        let space = clip.mount.map_or(0.0, |m| m.space);
        let rest = Placement { scale: own.scale * (1.0 - 2.0 * space), ..own };
        let zoomed = zoom::zoomed_at(clip, clip.media_at(t).as_secs_f64(), |at| self.pointer_at(clip.media, at));
        let drawn = zoomed.map_or(rest, |z| zoom::moved_in(rest, frame.display_aspect, self.aspect, z));
        // A transition moves and fades all of it together.
        let push = (p.x - own.x, p.y - own.y);
        let drawn = Placement { x: drawn.x + push.0, y: drawn.y + push.1, opacity: p.opacity, ..drawn };
        let Some(mount) = clip.mount else { return Ok((drawn, None, Vec::new())) };
        let mut behind = Vec::new();

        // Lengths in parts of the picture's height.
        let (w, h) = drawn.size(frame.display_aspect, self.aspect);
        let (wide, crop) = (w * self.aspect / h, drawn.crop);
        let size = (wide * (1.0 - crop.left - crop.right), 1.0 - crop.top - crop.bottom);
        let middle = (wide * (crop.left - crop.right) / 2.0, (crop.top - crop.bottom) / 2.0);
        let corner = mount.corners;
        let (sin, cos) = drawn.rotation.to_radians().sin_cos();
        // Fading, what is behind would show through the picture, so only
        // around it.
        let around = |at: (f64, f64), rotation: f64, by: f64| {
            (p.opacity < 1.0 && !cut).then_some(Hole { at, rotation, size: (size.0 * by, size.1 * by), corner: corner * by })
        };
        if mount.shadow > 0.0 && !cut {
            let out = SHADOW_BLUR / 2.0;
            let crop = Crop { left: crop.left - out / wide, right: crop.right - out / wide, top: crop.top - out, bottom: crop.bottom - out };
            let hole = around((middle.0 - SHADOW_DROP * sin, middle.1 - SHADOW_DROP * cos), 0.0, 1.0);
            behind.push(Layer {
                frame: self.shade.clone(),
                placement: Placement { y: drawn.y + SHADOW_DROP * h, opacity: p.opacity * mount.shadow, crop, ..drawn },
                own_size: Some((w / drawn.scale, h / drawn.scale)),
                look: Look::default(),
                effect: shot.effect,
                edge: Some(Edge { corner: corner.max(SHADOW_BLUR / 4.0), blur: SHADOW_BLUR, hole }),
            });
        }
        let ground = match mount.ground {
            Ground::None => None,
            Ground::Blend { from, to } => Some(self.blend(from, to)),
            Ground::Picture { media } => {
                let frame = self.still(media, None, on_screen)?;
                self.shapes.insert(media, Shape { aspect: frame.display_aspect, solid: frame.alpha.is_none() });
                Some(frame)
            }
        };
        if let Some(frame) = ground {
            // Large enough to fill the frame, less what is outside it. A blend
            // is stretched to it.
            let shape = if matches!(mount.ground, Ground::Picture { .. }) { frame.display_aspect } else { self.aspect };
            let (across, down) = ((shape / self.aspect).max(1.0), (self.aspect / shape).max(1.0));
            let (side, top) = ((1.0 - 1.0 / across) / 2.0, (1.0 - 1.0 / down) / 2.0);
            // In parts of this layer's height.
            let by = h / down;
            let at = ((drawn.x - push.0) * self.aspect / down + (middle.0 * cos - middle.1 * sin) * by, (drawn.y - push.1) / down + (middle.0 * sin + middle.1 * cos) * by);
            behind.push(Layer {
                frame,
                placement: Placement { x: push.0, y: push.1, opacity: p.opacity, crop: Crop { left: side, right: side, top, bottom: top }, ..Placement::default() },
                own_size: Some((across, down)),
                look: Look::default(),
                effect: shot.effect,
                edge: around(at, drawn.rotation, by).map(|hole| Edge { hole: Some(hole), ..Edge::default() }),
            });
        }
        Ok((drawn, (!cut).then_some(Edge { corner, ..Edge::default() }), behind))
    }

    fn blend(&mut self, from: Color, to: Color) -> Arc<VideoFrame> {
        if let Some((_, frame)) = self.blends.iter().find(|(of, _)| *of == (from, to)) {
            return frame.clone();
        }
        let frame = Arc::new(ground::blend(from, to));
        // Picking a colour goes through many.
        if self.blends.len() >= MAX_BLENDS {
            self.blends.remove(0);
        }
        self.blends.push(((from, to), frame.clone()));
        frame
    }

    /// What is drawn behind `shot`'s own picture, `frame`, drawn at `p`, where
    /// it has a blurred copy to fill what it leaves of the frame.
    fn behind(&mut self, shot: &Shot, p: Placement, frame: &Arc<VideoFrame>, look: &Look) -> Vec<Layer> {
        let (pushed, own) = (shot.placement, shot.clip.placement);
        if !p.backdrop || frame.alpha.is_some() || (shot.clip.mount.is_none() && own.covers(frame.display_aspect, self.aspect)) {
            return Vec::new();
        }
        let made = match self.backdrops.get(&shot.clip.id) {
            Some((of, made)) if Arc::ptr_eq(of, frame) => made.clone(),
            _ => Arc::new(backdrop::of(frame, self.aspect)),
        };
        self.backdrops.insert(shot.clip.id, (frame.clone(), made.clone()));
        // As large as the frame, and pushed along with the picture.
        let placement = Placement { x: pushed.x - own.x, y: pushed.y - own.y, opacity: p.opacity, ..Placement::default() };
        let layer = |effect| Layer { frame: made.clone(), placement, own_size: Some((1.0, 1.0)), look: look.clone(), effect, edge: None };
        if p.opacity >= 1.0 || p.rotation != 0.0 {
            return vec![layer(shot.effect)];
        }
        // Fading, it would show through the picture, so only around it.
        let (w, h) = p.size(frame.display_aspect, self.aspect);
        let edge = |middle: f64, size: f64, part: f64| (0.5 + middle + size * (part - 0.5)).clamp(0.0, 1.0);
        let (left, right) = (edge(p.x, w, p.crop.left), edge(p.x, w, 1.0 - p.crop.right));
        let (top, bottom) = (edge(p.y, h, p.crop.top), edge(p.y, h, 1.0 - p.crop.bottom));
        let around = [[0.0, 0.0, 1.0, top], [0.0, bottom, 1.0, 1.0], [0.0, top, left, bottom], [right, top, 1.0, bottom]];
        let seen = around.into_iter().filter(|[l, t, r, b]| l < r && t < b);
        seen.map(|window| layer(Effect { window: Some(window), ..shot.effect })).collect()
    }

    /// Playing on through the same clip: decodes forward from where it is.
    fn play_on(&mut self, clip: &Clip, t: Time, mut playing: Playing, on_screen: &[ClipId]) -> Result<Got, Error> {
        let source_time = self.source_time(clip, t);
        let source = self.source(clip, on_screen)?;
        let eps = source.frame_duration() * 0.01;
        loop {
            if playing.ahead.is_none() && !playing.ended {
                // No frame dropping here: with variable frame rate a
                // nominal-duration drop could skip the frame covering
                // `source_time`. The loop keeps the last frame at or
                // before it, converting a few extra when behind.
                // Sped up, most would only be skipped.
                playing.ahead = source.next((clip.speed.0 > Speed::NORMAL.0).then_some(source_time))?;
                playing.ended = playing.ahead.is_none();
            }
            match playing.ahead.take() {
                Some(a) if a.pts <= source_time + eps => playing.frame = a,
                other => {
                    playing.ahead = other;
                    break;
                }
            }
        }
        Ok(Got { playing, exact: true, decoded: 0, cached: false, prepared: false })
    }

    /// What was prepared for `clip` coming on screen at frame `index`.
    fn take_prepared(&mut self, clip: &Clip, index: i64) -> Option<(Cut, Ready)> {
        let i = self.wanted.iter().position(|c| c.index == index && c.clip == *clip)?;
        let cut = self.wanted.swap_remove(i);
        self.preparer.take(&cut).map(|ready| (cut, ready))
    }

    /// The word of the subtitle `clip` being said in the frame at `t`: the
    /// last to have started before that frame ends.
    fn lit(&self, clip: &Clip, t: Time) -> Option<Lit> {
        let said = self.said.get(&clip.id)?;
        let started = said.partition_point(|(at, _)| *at < t + self.rate.frame());
        let (_, part) = said.get(started.checked_sub(1)?)?;
        Some(Lit { part: part.clone(), color: self.project.look.accent })
    }

    /// `clip`'s title as last drawn, if it still looks like that with this
    /// `lit`.
    fn kept_title(&self, clip: &Clip, lit: Option<&Lit>) -> Option<&Arc<Drawn>> {
        let kept = self.titles.get(&clip.id)?;
        let same = kept.lit.as_ref() == lit && clip.title.as_ref() == Some(&kept.title) && titles::density(clip.placement.scale) == kept.density;
        same.then_some(&kept.drawn)
    }

    /// `clip`'s title, and how big it is in the frame.
    fn title_frame(&mut self, clip: &Clip, title: &Title, index: i64, on_screen: &[Clip]) -> (Got, (f64, f64)) {
        let got = |drawn: &Drawn, cached: bool, prepared| {
            let playing = Playing { clip: clip.id, frame: drawn.frame.clone(), ahead: None, ended: true };
            (Got { playing, exact: true, decoded: u32::from(!cached), cached, prepared }, drawn.size)
        };
        let lit = self.lit(clip, Time::from_frames(index, self.rate));
        if let Some(drawn) = self.kept_title(clip, lit.as_ref()) {
            return got(drawn, true, false);
        }
        let density = titles::density(clip.placement.scale);
        let (drawn, prepared) = match self.take_prepared(clip, index) {
            Some((_, Ready::Title(drawn))) => (drawn, true),
            _ => (Arc::new(titles::draw_lit(title, frame_size(&self.project), density, lit.as_ref())), false),
        };
        let kept: usize = self.titles.values().map(|k| ready_bytes(&k.drawn.frame)).sum();
        if kept + ready_bytes(&drawn.frame) > TITLE_BYTES {
            self.titles.retain(|id, _| on_screen.iter().any(|c| c.id == *id));
        }
        self.titles.insert(clip.id, Kept { title: title.clone(), lit, density, drawn: drawn.clone() });
        got(&drawn, false, prepared)
    }

    /// `clip`'s card as last laid out, if it still says the same.
    fn kept_card(&self, clip: &Clip) -> Option<&KeptCard> {
        self.cards.get(&clip.id).filter(|k| clip.card.as_ref() == Some(&k.card) && k.look == self.project.look && k.beats == self.beats_of(clip.id))
    }

    fn beats_of(&self, clip: ClipId) -> &[Option<f64>] {
        self.beats.get(&clip).map_or(&[], Vec::as_slice)
    }

    /// `clip`'s card as it is `on` screen, with its photo kept if it has one.
    /// It is drawn anew only while it moves.
    fn card_frame(&mut self, clip: &Clip, card: &Card, on: OnScreen, index: i64, on_screen: &[Clip]) -> Result<(Got, Arc<Laid>), Error> {
        let (mut prepared, mut photo) = (false, None);
        if self.kept_card(clip).is_none() {
            let laid = match self.take_prepared(clip, index) {
                Some((_, Ready::Card(laid, ready))) => {
                    prepared = true;
                    photo = ready;
                    laid
                }
                _ => Arc::new(cards::lay_out_timed(card, &self.project.look, self.beats_of(clip.id), frame_size(&self.project))),
            };
            // Laying one out again is quick; the pictures are large.
            self.cards.retain(|id, _| on_screen.iter().any(|c| c.id == *id));
            self.cards.insert(clip.id, KeptCard { card: card.clone(), look: self.project.look.clone(), beats: self.beats_of(clip.id).to_vec(), laid, last: None });
        }
        if let Some(media) = card.picture {
            self.still(media, photo, on_screen)?;
        }
        let kept = self.cards.get_mut(&clip.id).expect("just laid out");
        let (pose, density) = (kept.laid.pose(on), titles::density(clip.placement.scale));
        let last = kept.last.take().filter(|(p, d, _)| *p == pose && *d == density);
        let cached = last.is_some();
        let frame = last.map_or_else(|| kept.laid.draw(pose, density), |(.., frame)| frame);
        kept.last = Some((pose, density, frame.clone()));
        let playing = Playing { clip: clip.id, frame, ahead: None, ended: true };
        Ok((Got { playing, exact: true, decoded: u32::from(!cached), cached, prepared }, kept.laid.clone()))
    }

    /// `clip`'s scene as last made ready, if it is still the same.
    fn kept_scene(&self, clip: &Clip) -> Option<&KeptScene> {
        self.scenes.get(&clip.id).filter(|k| clip.scene.as_deref() == Some(&k.scene) && k.look == self.project.look)
    }

    /// `clip`'s scene as it is `on` screen, drawn anew only while something
    /// in it changes.
    fn scene_frame(&mut self, clip: &Clip, scene: &Scene, on: OnScreen, index: i64, on_screen: &[Clip]) -> Result<Got, Error> {
        let mut prepared = false;
        if self.kept_scene(clip).is_none() {
            let laid = match self.take_prepared(clip, index) {
                Some((_, Ready::Scene(laid))) => {
                    prepared = true;
                    laid
                }
                _ => {
                    let mut pictures = HashMap::new();
                    for id in scene.pictures() {
                        pictures.insert(id, self.still(id, None, on_screen)?);
                    }
                    Arc::new(scenes::lay_out(scene, &self.project.look, &pictures, frame_size(&self.project)))
                }
            };
            self.scenes.retain(|id, _| on_screen.iter().any(|c| c.id == *id));
            self.scenes.insert(clip.id, KeptScene { scene: scene.clone(), look: self.project.look.clone(), laid, last: None });
        }
        let kept = self.scenes.get_mut(&clip.id).expect("just made ready");
        let (pose, density) = (kept.laid.pose(on), titles::density(clip.placement.scale));
        let last = kept.last.take().filter(|(p, d, _)| *p == pose && *d == density);
        let cached = last.is_some();
        let frame = last.map_or_else(|| kept.laid.draw(&pose, density), |(.., frame)| frame);
        kept.last = Some((pose, density, frame.clone()));
        let playing = Playing { clip: clip.id, frame, ahead: None, ended: true };
        Ok(Got { playing, exact: true, decoded: u32::from(!cached), cached, prepared })
    }

    /// The still picture `media`: as kept, else as it was made `ready`, else
    /// decoded.
    fn still(&mut self, media: MediaId, ready: Option<Arc<VideoFrame>>, on_screen: &[Clip]) -> Result<Arc<VideoFrame>, Error> {
        if let Some((_, frame)) = self.stills.get(&media) {
            return Ok(frame.clone());
        }
        let path = self.file(media)?;
        let frame = match ready {
            Some(frame) => frame,
            None => Arc::new(decode::still(&path)?),
        };
        if self.stills.len() >= MAX_STILLS {
            self.stills.retain(|id, _| on_screen.iter().any(|c| c.uses(*id)));
        }
        self.stills.insert(media, (path, frame.clone()));
        Ok(frame)
    }

    fn still_frame(&mut self, clip: &Clip, index: i64, on_screen: &[Clip]) -> Result<Got, Error> {
        let cached = self.stills.contains_key(&clip.media);
        let ready = match self.take_prepared(clip, index) {
            Some((_, Ready::Still(frame))) if !cached => Some(frame),
            _ => None,
        };
        let prepared = ready.is_some();
        let frame = self.still(clip.media, ready, on_screen)?;
        let playing = Playing { clip: clip.id, frame, ahead: None, ended: true };
        Ok(Got { playing, exact: true, decoded: u32::from(!cached), cached, prepared })
    }

    /// A clip coming on screen, or a seek into it: positions its media.
    /// `None` when there is nothing to show.
    fn start(
        &mut self,
        clip: &Clip,
        index: i64,
        playback: bool,
        on_screen: &[ClipId],
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Option<Got>, Error> {
        let got = |frame, exact, decoded, cached, prepared| Got {
            playing: Playing { clip: clip.id, frame, ahead: None, ended: false },
            exact,
            decoded,
            cached,
            prepared,
        };
        // A cut that was prepared ahead: take over its decoder, in place of
        // one already open that this clip would have used.
        if playback && let Some((cut, Ready::Video(prepared))) = self.take_prepared(clip, index) {
            let (frames, seek) = FrameSource::prepared(prepared);
            self.sources.retain(|s| s.media != clip.media || (s.clip != clip.id && on_screen.contains(&s.clip)));
            self.make_room(on_screen);
            self.tick += 1;
            self.sources.push(Source { media: clip.media, path: cut.path, clip: clip.id, used: self.tick, frames });
            return Ok(Some(got(seek.frame, true, seek.decoded, false, true)));
        }
        let t = Time::from_frames(index, self.rate);
        let source_time = self.source_time(clip, t);
        let seek = self.source(clip, on_screen)?.seek_cancellable(source_time, cancelled)?;
        Ok(seek.map(|s| got(s.frame, s.exact, s.decoded, s.cached, false)))
    }
}

/// Draws `shot` as the transition `p` has it, `on` of the way through.
fn pass(shot: &mut Shot, p: &Passage, on: f64) {
    let Shot { placement, effect, .. } = shot;
    // How much of the clip is to be seen.
    let much = if p.entering { on } else { 1.0 - on };
    match p.transition.kind {
        TransitionKind::Dissolve => placement.opacity *= much,
        TransitionKind::Dip => {
            // Between two clips each has half of it, up to the cut.
            let much = if p.across { (much * 2.0 - 1.0).max(0.0) } else { much };
            effect.tint = Some((p.transition.color, 1.0 - much));
        }
        TransitionKind::Wipe => {
            let window = |from: f64, to: f64| match p.transition.direction {
                Direction::Right => [from, 0.0, to, 1.0],
                Direction::Left => [1.0 - to, 0.0, 1.0 - from, 1.0],
                Direction::Down => [0.0, from, 1.0, to],
                Direction::Up => [0.0, 1.0 - to, 1.0, 1.0 - from],
            };
            effect.window = Some(if p.entering { window(0.0, on) } else { window(on, 1.0) });
        }
        TransitionKind::Push => {
            // Sets off and arrives gently.
            let on = on * on * (3.0 - 2.0 * on);
            let by = if p.entering { on - 1.0 } else { on };
            match p.transition.direction {
                Direction::Right => placement.x += by,
                Direction::Left => placement.x -= by,
                Direction::Down => placement.y += by,
                Direction::Up => placement.y -= by,
            }
        }
    }
}

fn written_at(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

fn frame_size(project: &Project) -> (u32, u32) {
    (project.settings.width, project.settings.height)
}

fn decode_path(paths: Option<&MediaPaths>, original: &Path) -> PathBuf {
    paths.and_then(|p| p(original)).unwrap_or_else(|| original.to_path_buf())
}
