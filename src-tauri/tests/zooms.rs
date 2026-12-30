//! Headless tests of zooming in on a recording and setting it on a
//! background: the edits, and that the preview and the export draw the same.
//! They need a GPU adapter; a software one will do.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ffmpeg_next::frame;
use montague_lib::export::{Options, export};
use montague_lib::preview::decode;
use montague_lib::preview::frames::FrameSource;
use montague_lib::preview::renderer::{Compositor, Image};
use montague_lib::preview::timeline_video::TimelineVideo;
use montague_lib::project::framing::Framing;
use montague_lib::project::session::{Edit, NewTransition, Session};
use montague_lib::project::{Clip, ClipId, Color, Ground, Mount, MountChange, Project, Time, TrackKind, TransitionKind, Zoom, edit};
use montague_lib::screen::clicks;
use montague_lib::screen::movie::Movie;
use montague_lib::screen::pointer::{self, Button, Log, Moment, Trail};

const SIZE: (u32, u32) = (1280, 720);
/// Where the bright square in the recording is.
const SPOT: (f64, f64) = (0.8, 0.3);

fn folder(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn secs(s: f64) -> Time {
    Time::from_secs_f64(s)
}

fn near(got: f64, want: f64, by: f64, what: &str) {
    assert!((got - want).abs() <= by, "{what}: got {got}, want {want}");
}

/// Ten seconds of a grey screen with a bright square on it, and its pointer
/// file, with clicks on the square at 4 and 5.
fn recording(dir: &Path) -> PathBuf {
    decode::init().unwrap();
    let path = dir.join("Screen 1.mp4");
    let mut movie = Movie::start(&path, SIZE.0, SIZE.1, false).unwrap();
    let mut f = frame::Video::new(movie.format(), SIZE.0, SIZE.1);
    let stride = f.stride(0);
    let (x, y) = ((SPOT.0 * f64::from(SIZE.0)) as usize, (SPOT.1 * f64::from(SIZE.1)) as usize);
    for (row, line) in f.data_mut(0).chunks_mut(stride).enumerate() {
        line.fill(110);
        if row.abs_diff(y) < 24 {
            line[x - 24..x + 24].fill(230);
        }
    }
    for plane in 1..f.planes() {
        f.data_mut(plane).fill(128);
    }
    movie.picture(0.0, f).unwrap();
    movie.finish(10.0).unwrap();
    let mut log = Log::start(&pointer::beside(&path), SIZE.0, SIZE.1, None).unwrap();
    log.at(0.0, (0.2, 0.7), &[], None).unwrap();
    log.at(3.0, SPOT, &[], None).unwrap();
    log.at(4.0, SPOT, &[Button::Left], None).unwrap();
    log.at(5.0, SPOT, &[Button::Left], None).unwrap();
    log.at(8.0, (0.2, 0.7), &[], None).unwrap();
    log.flush().unwrap();
    path
}

/// A timeline with that recording on it, as it is after recording it.
fn recorded(name: &str) -> (Session, ClipId) {
    let path = recording(&folder(name));
    let mut s = Session::default();
    let moments = pointer::read(&pointer::beside(&path)).unwrap();
    s.add_recording(&decode::probe(&path).unwrap(), None, 10.0, &clicks::zooms(&moments, 10.0)).unwrap();
    s.edit(&Edit::SetFormat { width: 640, height: 360, rate: s.project().settings.rate }).unwrap();
    s.project().validate().unwrap();
    let id = videos(&s)[0].id;
    (s, id)
}

fn videos(s: &Session) -> Vec<Clip> {
    s.project().tracks.iter().filter(|t| t.kind == TrackKind::Video).flat_map(|t| t.clips.clone()).collect()
}

struct Drawer(TimelineVideo, Compositor);

impl Drawer {
    fn new(p: &Project) -> Drawer {
        Drawer(TimelineVideo::new(Arc::new(p.clone())), Compositor::new(p.settings.width, p.settings.height).expect("a GPU adapter, or a software one"))
    }

    fn at(&mut self, t: f64) -> Image {
        let shown = self.0.seek(t + 1e-4, &|| false).unwrap().unwrap();
        self.1.draw(shown.picture).unwrap()
    }
}

/// The pixel at a part of the way across and down, as red, green and blue.
fn rgb(image: &Image, x: f64, y: f64) -> [f64; 3] {
    let at = |v: f64, size: u32| ((v * f64::from(size)) as u32).min(size - 1);
    let i = ((at(y, image.height) * image.width + at(x, image.width)) * 4) as usize;
    [image.data[i + 2], image.data[i + 1], image.data[i]].map(f64::from)
}

/// The middle and the size of the bright square, in parts of the frame.
fn square(image: &Image) -> (f64, f64, f64) {
    let bright: Vec<(u32, u32)> = (0..image.width * image.height).filter(|i| image.data[(i * 4) as usize] > 200).map(|i| (i % image.width, i / image.width)).collect();
    assert!(!bright.is_empty(), "the square isn't there");
    let mean = |of: &dyn Fn(&(u32, u32)) -> u32, size: u32| (bright.iter().map(|p| f64::from(of(p))).sum::<f64>() / bright.len() as f64 + 0.5) / f64::from(size);
    (mean(&|p| p.0, image.width), mean(&|p| p.1, image.height), (bright.len() as f64).sqrt() / f64::from(image.height))
}

#[test]
fn a_recording_lands_on_a_background_and_zooms_in_on_its_clicks() {
    let (s, _) = recorded("zooms-land");
    let clip = &videos(&s)[0];
    assert_eq!((clip.zooms.len(), clip.mount), (1, Some(Mount::default())));
    assert_eq!((clip.zooms[0].from, clip.zooms[0].to), (secs(3.0), secs(6.5)));

    let mut d = Drawer::new(s.project());
    let rest = d.at(1.0);
    // Dusk, from one corner to the other.
    for (at, want) in [((0.0, 0.0), [64.0, 48.0, 79.0]), ((0.999, 0.999), [180.0, 98.0, 63.0]), ((0.999, 0.0), [122.0, 73.0, 71.0])] {
        let got = rgb(&rest, at.0, at.1);
        (0..3).for_each(|i| near(got[i], want[i], 4.0, "the background"));
    }
    let grey = rgb(&rest, 0.5, 0.5);
    near(grey[0], grey[2], 2.0, "the recording is as it was");
    // Its left side is at 6% and its corner round.
    near(rgb(&rest, 0.066, 0.5)[0], grey[0], 3.0, "just inside its side");
    assert!(rgb(&rest, 0.0615, 0.0625)[0] < grey[0] - 15.0, "its corner is cut off");
    // The shadow is darkest under it.
    let below = rgb(&rest, 0.5, 0.945)[0];
    assert!(below < rgb(&rest, 0.5, 0.995)[0] - 10.0, "{below}");
    let (x, y, size) = square(&rest);
    near(x, 0.5 + 0.3 * 0.88, 0.003, "the square's place");
    near(y, 0.5 - 0.2 * 0.88, 0.004, "the square's place");

    // At a click, twice as large and as near the middle as leaves no edge.
    let zoomed = d.at(4.5);
    let (x2, y2, size2) = square(&zoomed);
    near(size2 / size, 2.0, 0.1, "how much larger it is");
    near(x2, 0.5 + (0.3 * 1.76 - 0.38), 0.004, "in from the right as far as it goes");
    near(y2, 0.5 + (0.2 * -1.76 + 0.352), 0.004, "in the middle");
    let edge = rgb(&zoomed, 0.999, 0.999);
    near(edge[0], grey[0], 3.0, "no background shows");
    // And back out as it was.
    let after = d.at(8.0);
    assert_eq!(square(&after), (x, y, size));
}

#[test]
fn the_export_is_as_previewed() {
    let (mut s, id) = recorded("zooms-export");
    // Two halves on different backgrounds, one fading into the other.
    s.edit(&Edit::Split { at: 6.0, clips: vec![id] }).unwrap();
    let second = videos(&s)[1].id;
    let sea = Ground::Blend { from: Color::new(0x17, 0x38, 0x4a, 255), to: Color::new(0x4e, 0x8f, 0x86, 255) };
    s.edit(&Edit::Mount { clips: vec![second], on: true, change: MountChange { ground: Some(sea), space: Some(0.12), ..Default::default() } }).unwrap();
    s.edit(&Edit::SetTransition { clips: vec![second], edge: edit::Edge::Start, transition: Some(NewTransition { kind: TransitionKind::Dissolve, length: Some(1.0), direction: Default::default(), color: None }) }).unwrap();
    let out = folder("zooms-export-out").join("out.mp4");
    export(Arc::new(s.project().clone()), &out, &Options::default(), &mut |_| true).unwrap();
    let (mut frames, _) = FrameSource::open(&out).unwrap();
    let mut d = Drawer::new(s.project());
    for t in [0.0, 1.0, 3.3, 3.5, 4.5, 5.7, 6.0, 6.3, 9.0] {
        let shown = d.at(t);
        let frame = frames.seek(t + 1e-4).unwrap().unwrap().frame;
        let y = &frame.planes[0];
        let mut off = 0.0;
        for i in 0..y.width * y.height {
            let (px, py) = (i % y.width, i / y.width);
            let p = ((py * shown.width + px) * 4) as usize;
            let [b, g, r] = [shown.data[p], shown.data[p + 1], shown.data[p + 2]].map(f64::from);
            let luma = 16.0 + (0.2126 * r + 0.7152 * g + 0.0722 * b) * 219.0 / 255.0;
            off += (luma - f64::from(y.data[(py * y.stride + px) as usize])).abs();
        }
        let off = off / f64::from(y.width * y.height);
        assert!(off < 1.5, "at {t} they are {off} apart");
    }
}

#[test]
fn what_is_behind_never_shows_through_a_fading_picture() {
    let (mut s, id) = recorded("zooms-fade");
    let white = Ground::Blend { from: Color::WHITE, to: Color::WHITE };
    s.edit(&Edit::SetZooms { clips: vec![id], zooms: Vec::new() }).unwrap();
    let change = montague_lib::project::session::PlacementChange { opacity: Some(0.5), rotation: Some(20.0), ..Default::default() };
    for shadow in [0.0, 1.0] {
        s.edit(&Edit::Mount { clips: vec![id], on: true, change: MountChange { ground: Some(white), shadow: Some(shadow), space: Some(0.2), ..Default::default() } }).unwrap();
        s.edit(&Edit::Place { clips: vec![id], change: Default::default(), reset: true, at: None }).unwrap();
        let whole = rgb(&Drawer::new(s.project()).at(1.0), 0.5, 0.5)[0];
        s.edit(&Edit::Place { clips: vec![id], change, reset: false, at: None }).unwrap();
        let image = Drawer::new(s.project()).at(1.0);
        near(rgb(&image, 0.5, 0.5)[0], whole / 2.0, 2.0, "half of the picture over black, and nothing else");
        near(rgb(&image, 0.01, 0.01)[0], 127.5, 2.0, "half of the background");
    }
}

#[test]
fn zooms_stay_on_what_they_are_on() {
    let (mut s, id) = recorded("zooms-stay");
    let zooms = videos(&s)[0].zooms.clone();
    s.edit(&Edit::Split { at: 2.0, clips: vec![id] }).unwrap();
    s.edit(&Edit::Delete { clips: vec![id], ripple: true }).unwrap();
    let rest = videos(&s)[0].id;
    s.edit(&Edit::SetSpeed { clips: vec![rest], speed: Some(2.0), reverse: None, ripple: true }).unwrap();
    assert_eq!(videos(&s)[0].zooms, zooms);
    // The click at 4 is a second in now.
    let mut d = Drawer::new(s.project());
    near(square(&d.at(1.2)).2 / square(&d.at(0.0)).2, 2.0, 0.1, "zoomed in then");

    // Brought back, what was cut joins on again, as it was.
    s.undo().unwrap();
    s.undo().unwrap();
    let mid = videos(&s)[1].id;
    s.edit(&Edit::Split { at: 7.0, clips: vec![mid] }).unwrap();
    s.edit(&Edit::Split { at: 8.0, clips: vec![videos(&s)[2].id] }).unwrap();
    let gone = videos(&s)[2].id;
    s.edit(&Edit::Delete { clips: vec![gone], ripple: true }).unwrap();
    let media = videos(&s)[0].media;
    s.edit(&Edit::Restore { media, from: 7.0, to: 8.0, at: None }).unwrap();
    let after = videos(&s);
    assert_eq!((after.len(), after[1].id), (2, mid));
    assert!(after.iter().all(|c| c.zooms == zooms && c.mount == Some(Mount::default())));
}

#[test]
fn it_follows_the_pointer_where_that_is_known() {
    let (mut s, id) = recorded("zooms-follow");
    let zoom = Zoom { from: secs(1.0), to: secs(9.5), by: 2.0, x: 0.5, y: 0.5, follow: true };
    s.edit(&Edit::Mount { clips: vec![id], on: false, change: Default::default() }).unwrap();
    s.edit(&Edit::SetZooms { clips: vec![id], zooms: vec![zoom] }).unwrap();
    // On the square, which is as near the right as it goes.
    let (x, y, _) = square(&Drawer::new(s.project()).at(5.0));
    near(x, 0.5 + 0.6 - 0.5, 0.005, "across");
    near(y, 0.5 - 0.4 + 0.4, 0.005, "down");

    // Without the file, it stays where it was put.
    let media = videos(&s)[0].media;
    std::fs::remove_file(pointer::beside(&s.project().media[&media].path)).unwrap();
    assert!(clicks::on_clicks(s.project(), &[id]).is_err());
    s.edit(&Edit::SetZooms { clips: vec![id], zooms: vec![Zoom { x: 0.7, y: 0.4, ..zoom }] }).unwrap();
    let (x, y, _) = square(&Drawer::new(s.project()).at(5.0));
    near(x, 0.5 + 0.2, 0.005, "across, where it was put");
    near(y, 0.5 - 0.2, 0.005, "down, where it was put");
}

#[test]
fn a_trail_is_smooth_and_goes_where_the_pointer_does() {
    let at = |t: f64, x: f64| Moment { t, x, y: 0.5, click: None, shape: None };
    let trail = Trail::of(&[at(0.0, 0.2), at(5.0, 0.8), at(10.0, 1.7)]);
    near(trail.at(0.0).unwrap().0, 0.2, 1e-9, "at first");
    near(trail.at(5.0).unwrap().0, 0.5, 0.02, "half way as it jumps");
    near(trail.at(7.0).unwrap().0, 0.8, 1e-9, "there");
    assert!(trail.at(99.0).unwrap().0 <= 1.0, "and never outside the picture");
    let steps: Vec<f64> = (0..300).map(|i| trail.at(f64::from(i) / 30.0).unwrap().0).collect();
    assert!(steps.windows(2).all(|w| (w[1] - w[0]).abs() < 0.02));
    assert!(Trail::of(&[]).at(1.0).is_none());
}

#[test]
fn backgrounds_are_changed_a_step_at_a_time() {
    let (mut s, id) = recorded("zooms-mount");
    let set = |s: &mut Session, change| s.edit(&Edit::Mount { clips: vec![id], on: true, change });
    let now = |s: &Session| videos(s)[0].mount;
    // Dragged, it is one step.
    for space in [0.07, 0.08, 9.0] {
        set(&mut s, MountChange { space: Some(space), ..Default::default() }).unwrap();
    }
    assert_eq!(now(&s).unwrap().space, Mount::MOST_SPACE);
    set(&mut s, MountChange { corners: Some(0.1), ..Default::default() }).unwrap();
    s.undo().unwrap();
    s.undo().unwrap();
    assert_eq!(now(&s), Some(Mount::default()));
    assert!(set(&mut s, MountChange { shadow: Some(f64::NAN), ..Default::default() }).is_err());
    let media = videos(&s)[0].media;
    assert!(set(&mut s, MountChange { ground: Some(Ground::Picture { media }), ..Default::default() }).is_err(), "a video isn't a background");

    // Filling the frame leaves nothing for one.
    s.edit(&Edit::Frame { clips: vec![id], framing: Framing::CENTRE }).unwrap();
    assert_eq!((now(&s), videos(&s)[0].zooms.len()), (None, 1));
    s.undo().unwrap();

    // None for words.
    s.edit(&Edit::AddTitle { at: 0.0, length: None, style: Default::default(), title: Default::default(), change: Default::default() }).unwrap();
    let title = videos(&s).into_iter().find(|c| c.title.is_some()).unwrap().id;
    assert!(s.edit(&Edit::Mount { clips: vec![title], on: true, change: Default::default() }).is_err());
    assert!(s.edit(&Edit::SetZooms { clips: vec![title], zooms: Vec::new() }).is_err());

    // Kept with the project, and left out of clips without them.
    let dir = folder("zooms-saved").join("a.montague");
    s.save(Some(&dir)).unwrap();
    assert!(Session::open(&dir).unwrap().project() == s.project());
    let text = serde_json::to_string(&videos(&s).into_iter().find(|c| c.title.is_some())).unwrap();
    assert!(!text.contains("zooms") && !text.contains("mount"));
}

#[test]
fn an_image_can_be_the_background() {
    let dir = folder("zooms-picture");
    let (mut s, id) = recorded("zooms-picture-of");
    // Tall and red, so it is enlarged to the frame's width.
    let path = dir.join("red.ppm");
    let mut data = b"P6 40 80 255\n".to_vec();
    data.extend([200u8, 0, 0].repeat(40 * 80));
    std::fs::write(&path, data).unwrap();
    s.import_unplaced(&[decode::probe(&path).unwrap()]).unwrap();
    let image = s.project().media.values().find(|m| m.still).unwrap().id;
    s.edit(&Edit::Mount { clips: vec![id], on: true, change: MountChange { ground: Some(Ground::Picture { media: image }), ..Default::default() } }).unwrap();
    assert!(s.edit(&Edit::RemoveMedia { media: vec![image] }).is_err(), "it is used");
    let drawn = Drawer::new(s.project()).at(1.0);
    for at in [(0.01, 0.01), (0.99, 0.5), (0.5, 0.99)] {
        let [r, g, _] = rgb(&drawn, at.0, at.1);
        assert!(r > 80.0 && g < 20.0, "{r} {g} at {at:?}");
    }
    near(rgb(&drawn, 0.01, 0.01)[0], 200.0, 8.0, "away from the shadow");
}
