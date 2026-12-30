//! Headless tests of drawing the pointer over a recording that is without it:
//! that it points at what the real one did, however the picture is placed.
//! They need a GPU adapter; a software one will do.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ffmpeg_next::frame;
use montague_lib::export::{Options, export};
use montague_lib::preview::decode;
use montague_lib::preview::frames::FrameSource;
use montague_lib::preview::renderer::{Compositor, Image};
use montague_lib::preview::timeline_video::TimelineVideo;
use montague_lib::project::session::{Edit, PlacementChange, Session};
use montague_lib::project::{Clip, ClipId, Cursor, CursorChange, Project, Time, TrackKind, Zoom};
use montague_lib::screen::movie::Movie;
use montague_lib::screen::pointer::{self, Button, Log, Pointer, Shape};

const SIZE: (u32, u32) = (1280, 720);
/// A point of a screen 720 points high.
const POINT: f64 = 1.0 / 720.0;
/// Where it rests and clicks.
const SPOT: (f64, f64) = (0.6, 0.4);

/// Where the pointer is at second `t`: on its way until 4, then on the spot,
/// where it clicks at 5, and off again from 8.
fn path(t: f64) -> (f64, f64) {
    let on = if t < 4.0 { t / 4.0 } else { 1.0 };
    let off = ((t - 8.0) / 2.0).clamp(0.0, 1.0);
    // Shaking, as a hand does.
    let shake = if t < 4.0 { 0.004 * (t * 40.0).sin() * (1.0 - on) } else { 0.0 };
    (0.2 + (SPOT.0 - 0.2) * on + 0.2 * off + shake, 0.8 + (SPOT.1 - 0.8) * on + shake)
}

/// Ten seconds of a grey screen, and its pointer file.
fn recording(name: &str, point: Option<f64>) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    decode::init().unwrap();
    let file = dir.join("Screen 1.mp4");
    let mut movie = Movie::start(&file, SIZE.0, SIZE.1, false).unwrap();
    let mut f = frame::Video::new(movie.format(), SIZE.0, SIZE.1);
    f.data_mut(0).fill(110);
    for plane in 1..f.planes() {
        f.data_mut(plane).fill(128);
    }
    movie.picture(0.0, f).unwrap();
    movie.finish(10.0).unwrap();
    let mut log = Log::start(&pointer::beside(&file), SIZE.0, SIZE.1, point).unwrap();
    let mut clicked = false;
    for i in 0..1250 {
        let t = f64::from(i) * 0.008;
        let clicks: &[Button] = if t >= 5.0 && !clicked { &[Button::Left] } else { &[] };
        clicked |= !clicks.is_empty();
        log.at(t, path(t), clicks, Some(Shape::Arrow)).unwrap();
    }
    log.flush().unwrap();
    file
}

/// A timeline with that recording filling it.
fn recorded(name: &str, point: Option<f64>) -> (Session, ClipId) {
    let file = recording(name, point);
    let mut s = Session::default();
    s.add_recording(&decode::probe(&file).unwrap(), None, 10.0, &[]).unwrap();
    s.edit(&Edit::SetFormat { width: SIZE.0, height: SIZE.1, rate: s.project().settings.rate }).unwrap();
    let id = clip(&s).id;
    s.edit(&Edit::Mount { clips: vec![id], on: false, change: Default::default() }).unwrap();
    (s, id)
}

fn clip(s: &Session) -> Clip {
    s.project().tracks.iter().find(|t| t.kind == TrackKind::Video && !t.clips.is_empty()).unwrap().clips[0].clone()
}

fn set(s: &mut Session, id: ClipId, change: CursorChange) {
    s.edit(&Edit::SetCursor { clips: vec![id], change }).unwrap();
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

/// The dark pixels of the arrow, but not the black around a smaller picture.
fn dark(image: &Image) -> Vec<(f64, f64)> {
    let (w, all) = (image.width, image.width * image.height);
    (0..all).filter(|i| (5..45).contains(&image.data[(i * 4) as usize])).map(|i| (f64::from(i % w) + 0.5, f64::from(i / w) + 0.5)).collect()
}

/// Its tip, pixels: the furthest up of its left side.
fn tip(image: &Image) -> (f64, f64) {
    let dark = dark(image);
    assert!(!dark.is_empty(), "there is no pointer");
    dark.into_iter().min_by(|a, b| (a.0 + a.1).total_cmp(&(b.0 + b.1))).unwrap()
}

fn points_at(image: &Image, place: (f64, f64), what: &str) {
    let (got, want) = (tip(image), (place.0 * f64::from(image.width), place.1 * f64::from(image.height)));
    // The point itself is too thin to be all dark.
    assert!((got.0 - want.0 - 1.0).abs() < 1.5 && (got.1 - want.1 - 2.0).abs() < 1.7, "{what}: got {got:?}, want {want:?}");
}

const EXACT: CursorChange = CursorChange { shown: None, size: None, smooth: Some(0.0), clicks: Some(false), hides: None };

#[test]
fn it_points_where_the_real_one_did() {
    let (mut s, id) = recorded("cursor-exact", Some(POINT));
    assert_eq!(clip(&s).cursor, Cursor::default());
    set(&mut s, id, EXACT);
    let mut d = Drawer::new(s.project());
    for i in 0..48 {
        let t = f64::from(i) * 0.2;
        points_at(&d.at(t), path(t), &format!("at {t}"));
    }
    let small = dark(&d.at(6.0)).len() as f64;
    set(&mut s, id, CursorChange { size: Some(3.2), ..Default::default() });
    let image = Drawer::new(s.project()).at(6.0);
    points_at(&image, SPOT, "twice as large");
    let grown = dark(&image).len() as f64 / small;
    assert!((3.4..4.7).contains(&grown), "{grown}");
}

#[test]
fn smoothed_it_is_still_right_where_it_clicks() {
    let (mut s, id) = recorded("cursor-smooth", Some(POINT));
    set(&mut s, id, CursorChange { smooth: Some(1.0), clicks: Some(false), ..Default::default() });
    points_at(&Drawer::new(s.project()).at(5.0), SPOT, "at the click");
    let file = &s.project().media.values().next().unwrap().path;
    let track = Pointer::of(file).unwrap().drawn.unwrap();
    // How much it turns about on the way, with its shakes and without.
    let shakes = |smooth: f64| (100..300).map(|i| f64::from(i) * 0.01).map(|t| [t - 0.01, t, t + 0.01].map(|t| track.at(t, smooth).unwrap().at.0)).map(|[a, b, c]| (a + c - 2.0 * b).abs()).sum::<f64>();
    assert!(shakes(1.0) < shakes(0.0) / 4.0, "{} {}", shakes(1.0), shakes(0.0));
    // And never far off, nor jumping.
    let mut last = track.at(0.0, 1.0).unwrap().at;
    for i in 1..995 {
        let t = f64::from(i) * 0.01;
        let (at, real) = (track.at(t, 1.0).unwrap().at, track.really(t));
        assert!((at.0 - real.0).hypot(at.1 - real.1) < 0.03 && (at.0 - last.0).hypot(at.1 - last.1) < 0.01, "at {t}: {at:?}, really {real:?}");
        last = at;
    }
}

#[test]
fn it_stays_on_its_place_in_a_picture_that_is_moved_zoomed_and_turned() {
    let (mut s, id) = recorded("cursor-placed", Some(POINT));
    set(&mut s, id, EXACT);
    s.edit(&Edit::Place { clips: vec![id], change: PlacementChange { scale: Some(0.5), x: Some(0.1), y: Some(-0.2), ..Default::default() }, reset: false, at: None }).unwrap();
    points_at(&Drawer::new(s.project()).at(6.0), (0.5 + 0.1 + (SPOT.0 - 0.5) * 0.5, 0.5 - 0.2 + (SPOT.1 - 0.5) * 0.5), "moved and smaller");
    s.edit(&Edit::Place { clips: vec![id], change: PlacementChange { rotation: Some(90.0), ..Default::default() }, reset: false, at: None }).unwrap();
    // Turned right, its tip is its furthest right and up.
    let image = Drawer::new(s.project()).at(6.0);
    let got = dark(&image).into_iter().max_by(|a, b| (a.0 - a.1).total_cmp(&(b.0 - b.1))).unwrap();
    let wide = f64::from(SIZE.0) / f64::from(SIZE.1);
    let want = ((0.6 - (SPOT.1 - 0.5) * 0.5 / wide) * f64::from(SIZE.0), (0.3 + (SPOT.0 - 0.5) * 0.5 * wide) * f64::from(SIZE.1));
    assert!((got.0 - want.0 + 2.0).abs() < 1.7 && (got.1 - want.1 - 1.0).abs() < 1.5, "turned: got {got:?}, want {want:?}");
    s.edit(&Edit::Place { clips: vec![id], change: Default::default(), reset: true, at: None }).unwrap();
    let secs = Time::from_secs_f64;
    s.edit(&Edit::SetZooms { clips: vec![id], zooms: vec![Zoom { from: secs(4.0), to: secs(8.0), by: 2.0, x: SPOT.0, y: SPOT.1, follow: false }] }).unwrap();
    points_at(&Drawer::new(s.project()).at(6.0), (0.5, 0.5), "zoomed in on");
}

#[test]
fn clicks_make_a_ring_and_a_resting_one_can_hide() {
    let (mut s, id) = recorded("cursor-ring", Some(POINT));
    let coloured = |image: &Image| image.data.as_chunks::<4>().0.iter().filter(|p| p[0].abs_diff(p[2]) > 40).count();
    let mut d = Drawer::new(s.project());
    let (before, on, after) = (coloured(&d.at(4.9)), coloured(&d.at(5.2)), coloured(&d.at(5.7)));
    assert!(before == 0 && on > 100 && after == 0, "{before} {on} {after}");
    set(&mut s, id, CursorChange { hides: Some(true), ..Default::default() });
    let mut d = Drawer::new(s.project());
    assert!(!dark(&d.at(5.5)).is_empty(), "it has only just clicked");
    assert!(dark(&d.at(7.3)).is_empty(), "it has rested for two seconds");
    assert!(!dark(&d.at(8.1)).is_empty(), "it moves again");
    set(&mut s, id, CursorChange { shown: Some(false), ..Default::default() });
    let image = Drawer::new(s.project()).at(5.2);
    assert!(dark(&image).is_empty() && coloured(&image) == 0, "taken off");
}

#[test]
fn only_a_recording_without_it_gets_one() {
    let (s, _) = recorded("cursor-in-picture", None);
    assert!(dark(&Drawer::new(s.project()).at(6.0)).is_empty(), "it is in the picture already");
}

#[test]
fn the_export_has_it_too() {
    let (s, _) = recorded("cursor-export", Some(POINT));
    let p = s.project();
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("cursor-export/out.mp4");
    export(Arc::new(p.clone()), &out, &Options::default(), &mut |_| true).unwrap();
    let mut d = Drawer::new(p);
    let (mut source, _) = FrameSource::open(&out).unwrap();
    for t in [1.0, 5.2, 9.0] {
        let shown = d.at(t);
        let got = source.seek(t + 1e-4).unwrap().unwrap().frame;
        let luma = &got.planes[0];
        let (mut off, mut darkest) = (0.0, 255);
        for (i, px) in shown.data.as_chunks::<4>().0.iter().enumerate() {
            let (x, y) = (i % shown.width as usize, i / shown.width as usize);
            let is = luma.data[y * luma.stride as usize + x];
            darkest = darkest.min(is);
            let want = 16.0 + (0.0722 * f64::from(px[0]) + 0.7152 * f64::from(px[1]) + 0.2126 * f64::from(px[2])) * 219.0 / 255.0;
            off += (f64::from(is) - want).abs();
        }
        assert!(off / f64::from(shown.width * shown.height) < 1.5 && darkest < 60, "at {t}");
    }
}

#[test]
fn how_it_looks_is_checked_kept_and_undone() {
    let (mut s, id) = recorded("cursor-edits", Some(POINT));
    assert!(!serde_json::to_string(&clip(&s)).unwrap().contains("cursor"), "the usual isn't written");
    set(&mut s, id, CursorChange { size: Some(99.0), smooth: Some(-1.0), ..Default::default() });
    assert_eq!((clip(&s).cursor.size, clip(&s).cursor.smooth), (Cursor::MOST, 0.0));
    let read: Clip = serde_json::from_str(&serde_json::to_string(&clip(&s)).unwrap()).unwrap();
    assert_eq!(read.cursor, clip(&s).cursor);
    assert!(s.edit(&Edit::SetCursor { clips: vec![id], change: CursorChange { size: Some(f64::NAN), ..Default::default() } }).is_err());
    s.undo().unwrap();
    assert_eq!(clip(&s).cursor, Cursor::default());
}
