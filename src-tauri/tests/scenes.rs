//! Headless tests of scenes: that layers are drawn where and when their
//! values say, that cutting and exporting changes nothing about that, and
//! that what can't be drawn is refused with what to put right.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use montague_lib::export::{Options, export};
use montague_lib::preview::decode::{self, Media};
use montague_lib::preview::renderer::{Compositor, Image};
use montague_lib::preview::scenes;
use montague_lib::preview::timeline_video::TimelineVideo;
use montague_lib::project::session::{Edit, Session};
use montague_lib::project::{Clip, LayerChange, Motion, OnScreen, Paint, Project, Rate, Scene, SceneChange, SceneLayer};
use serde_json::{Value, json};

const WIDE: (u32, u32) = (1280, 720);

fn layers(layers: Value) -> Vec<SceneLayer> {
    serde_json::from_value(layers).unwrap()
}

fn scene(of: Value) -> Scene {
    Scene { name: "Test".into(), motion: Motion::None, backdrop: None, layers: layers(of) }
}

fn with_scene(scene: Scene, length: f64) -> Session {
    let mut session = Session::default();
    session.edit(&Edit::SetFormat { width: WIDE.0, height: WIDE.1, rate: Rate { num: 30, den: 1 } }).unwrap();
    session.edit(&Edit::AddScene { at: 0.0, length, scene: Box::new(scene), cue: None }).unwrap();
    session
}

fn clips(session: &Session) -> Vec<Clip> {
    session.project().tracks.iter().flat_map(|t| t.clips.clone()).collect()
}

fn composed(project: &Project, t: f64) -> Image {
    let shown = TimelineVideo::new(Arc::new(project.clone())).seek(t, &|| false).unwrap().unwrap();
    Compositor::new(project.settings.width, project.settings.height).unwrap().draw(shown.picture).unwrap()
}

/// The colour at a place on the scene's canvas: red, green, blue.
fn at(image: &Image, x: f64, y: f64) -> [u8; 3] {
    let unit = f64::from(image.width.min(image.height)) / 1000.0;
    let (px, py) = ((f64::from(image.width) / 2.0 + x * unit) as u32, (f64::from(image.height) / 2.0 + y * unit) as u32);
    let i = ((py * image.width + px) * 4) as usize;
    [image.data[i + 2], image.data[i + 1], image.data[i]]
}

fn is_near(a: [u8; 3], b: [u8; 3]) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 4)
}

const RED: [u8; 3] = [255, 0, 0];
const GREEN: [u8; 3] = [0, 255, 0];
const BLACK: [u8; 3] = [0, 0, 0];

#[test]
fn layers_are_where_their_values_say() {
    let made = scene(json!([
        { "name": "box", "kind": "rectangle", "x": -400, "y": 100, "width": 200, "height": 100, "fill": "#ff0000" },
        { "name": "dot", "kind": "ellipse", "x": -400, "y": 100, "width": 40, "height": 40, "fill": "#00ff00" },
        { "name": "pair", "kind": "group", "x": 400, "rotation": 90, "scale": 2 },
        // Turned and enlarged with its group: 100 right of it becomes 200 below.
        { "name": "in it", "kind": "rectangle", "group": "pair", "x": 100, "width": 40, "height": 40, "fill": "#ff0000" },
        { "name": "not shown", "kind": "rectangle", "width": 100, "height": 100, "fill": "#ff0000", "hidden": true }
    ]));
    let image = composed(with_scene(made, 2.0).project(), 1.0);
    assert!(is_near(at(&image, -480.0, 100.0), RED) && is_near(at(&image, -400.0, 100.0), GREEN), "the later one is in front");
    assert!(is_near(at(&image, -400.0, 160.0), BLACK) && is_near(at(&image, -290.0, 100.0), BLACK));
    assert!(is_near(at(&image, 400.0, 200.0), RED) && is_near(at(&image, 400.0, 230.0), RED) && is_near(at(&image, 500.0, 0.0), BLACK));
    assert!(is_near(at(&image, 0.0, 0.0), BLACK), "hidden");
}

#[test]
fn values_change_with_time_and_lines_draw_themselves() {
    let made = scene(json!([
        { "name": "bar", "kind": "rectangle", "x": -500, "width": 100, "height": 1, "fill": "#ff0000",
          "keys": { "height": [{ "at": 1, "value": 0, "ease": "linear" }, { "at": 2, "value": 400 }], "y": [{ "at": 1, "value": 200, "ease": "linear" }, { "at": 2, "value": 0 }] } },
        { "name": "line", "kind": "path", "path": "M -200 0 H 200", "stroke": "#00ff00", "line": 20, "arrow": true, "keys": { "drawn": [{ "at": 1, "value": 0, "ease": "linear" }, { "at": 2, "value": 1 }] } }
    ]));
    let session = with_scene(made, 3.0);
    let see = |t: f64| composed(session.project(), t);
    let before = see(0.5);
    assert!(is_near(at(&before, -500.0, 190.0), BLACK) && is_near(at(&before, -198.0, 0.0), BLACK), "nothing yet");
    let half = see(1.5);
    // It grows up from its foot at 200.
    assert!(is_near(at(&half, -500.0, 190.0), RED) && is_near(at(&half, -500.0, 20.0), RED) && is_near(at(&half, -500.0, -30.0), BLACK));
    assert!(is_near(at(&half, -100.0, 0.0), GREEN) && is_near(at(&half, 60.0, 0.0), BLACK));
    assert!(is_near(at(&half, -30.0, 28.0), GREEN), "the arrowhead is where it has got to");
    let after = see(2.5);
    assert!(is_near(at(&after, -500.0, -190.0), RED) && is_near(at(&after, 190.0, 0.0), GREEN));
}

#[test]
fn numbers_count() {
    let text = |t: &str| layers(json!([{ "name": "n", "kind": "text", "text": t }])).remove(0);
    assert_eq!(text("{n} of {n,}").says(-1_234_567.4), "-1234567 of -1,234,567");
    assert_eq!(text("{n,}").says(999.6), "1,000");
    assert_eq!(text("as it is").says(3.0), "as it is");
    let made = scene(json!([{ "name": "n", "kind": "text", "text": "{n}", "size": 200, "keys": { "number": [{ "at": 0, "value": 0, "ease": "linear" }, { "at": 1, "value": 10 }] } }]));
    let session = with_scene(made, 2.0);
    let ink = |t: f64| composed(session.project(), t).data.as_chunks::<4>().0.iter().filter(|p| p[1] > 200).count();
    assert!(ink(1.5) > ink(0.1) * 5 / 4, "10 is more than 0");
}

#[test]
fn text_starts_ends_or_is_centred_where_it_is_placed() {
    let across = |align: &str| {
        let made = scene(json!([{ "name": "t", "kind": "text", "text": "HHHH", "size": 100, "align": align, "fill": "#ffffff" }]));
        let image = composed(with_scene(made, 1.0).project(), 0.5);
        let lit = |x: u32| (0..image.height).any(|y| image.data[((y * image.width + x) * 4) as usize] > 150);
        let columns: Vec<u32> = (0..image.width).filter(|&x| lit(x)).collect();
        (f64::from(columns[0]) - 640.0, f64::from(*columns.last().unwrap()) - 640.0)
    };
    let (left, right, middle) = (across("left"), across("right"), across("center"));
    assert!((0.0..12.0).contains(&left.0) && left.1 > 100.0, "{left:?}");
    assert!((-12.0..=0.0).contains(&right.1) && right.0 < -100.0, "{right:?}");
    assert!((middle.0 + middle.1).abs() < 6.0, "{middle:?}");
}

#[test]
fn a_picture_keeps_its_colours_and_is_cropped_to_fit() {
    let dir = std::env::temp_dir().join(format!("montague-scenes-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("wide.ppm");
    let (width, height) = (3000usize, 1000usize);
    let mut ppm = format!("P6 {width} {height} 255\n").into_bytes();
    ppm.extend((0..width * height).flat_map(|i| if i % width < width / 3 { [200, 30, 30] } else if i % width < 2 * width / 3 { [30, 160, 30] } else { [30, 30, 200] }));
    std::fs::write(&path, ppm).unwrap();
    let mut session = Session::default();
    session.edit(&Edit::SetFormat { width: WIDE.0, height: WIDE.1, rate: Rate { num: 30, den: 1 } }).unwrap();
    session.import_unplaced(&[decode::probe(&path).unwrap()]).unwrap();
    let media = *session.project().media.keys().next().unwrap();
    let made = scene(json!([
        { "name": "whole", "kind": "picture", "media": media, "y": -250, "width": 900 },
        { "name": "square", "kind": "picture", "media": media, "y": 250, "width": 300, "height": 300 }
    ]));
    session.edit(&Edit::AddScene { at: 0.0, length: 2.0, scene: Box::new(made), cue: None }).unwrap();
    let image = composed(session.project(), 1.0);
    for (x, y, color) in [(-400.0, -250.0, [200, 30, 30]), (0.0, -250.0, [30, 160, 30]), (400.0, -250.0, [30, 30, 200]), (-400.0, -90.0, BLACK), (-140.0, 250.0, [30, 160, 30]), (140.0, 390.0, [30, 160, 30]), (170.0, 250.0, BLACK)] {
        assert!(is_near(at(&image, x, y), color), "at {x}, {y}: {:?}, not {color:?}", at(&image, x, y));
    }
    assert!(session.edit(&Edit::RemoveMedia { media: vec![media] }).is_err(), "it is in use");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn it_fades_as_a_whole_and_plays_through_a_split() {
    let mut made = scene(json!([{ "name": "box", "kind": "rectangle", "width": 400, "height": 400, "fill": "#ff0000", "keys": { "x": [{ "at": 0, "value": -300 }, { "at": 4, "value": 300 }] } }]));
    made.motion = Motion::Calm;
    made.backdrop = Some(Paint::Own("#0000ff".parse().unwrap()));
    let mut session = with_scene(made, 4.0);
    let blue = |s: &Session, t: f64| at(&composed(s.project(), t), 700.0, 400.0)[2];
    assert!(blue(&session, 0.0) < 40 && blue(&session, 2.0) > 250 && blue(&session, 119.0 / 30.0) < 40);
    let times = [0.1, 1.5, 2.0, 2.1, 3.9];
    let whole = times.map(|t| composed(session.project(), t));
    session.edit(&Edit::Split { at: 2.0, clips: vec![clips(&session)[0].id] }).unwrap();
    assert_eq!(clips(&session).len(), 2);
    for (t, whole) in times.iter().zip(&whole) {
        assert_eq!(composed(session.project(), *t).data, whole.data, "at {t}");
    }
    // Changing half of it changes all of it.
    let change = SceneChange { layers: vec![LayerChange { name: "box".into(), fill: Some(Paint::Accent), ..Default::default() }], ..Default::default() };
    session.edit(&Edit::SetScene { clip: clips(&session)[1].id, change: Box::new(change) }).unwrap();
    assert!(clips(&session).iter().all(|c| c.scene.as_ref().unwrap().layers[0].fill == Some(Paint::Accent)));
}

#[test]
fn changes_put_take_out_and_type() {
    let made = scene(json!([
        { "name": "g", "kind": "group" },
        { "name": "a", "kind": "text", "group": "g", "text": "a" },
        { "name": "b", "kind": "text", "text": "b" }
    ]));
    let mut session = with_scene(made.clone(), 2.0);
    let clip = clips(&session)[0].id;
    let set = |s: &mut Session, change: SceneChange| s.edit(&Edit::SetScene { clip, change: Box::new(change) });
    let now = |s: &Session| *clips(s)[0].scene.clone().unwrap();
    for text in ["", "n", "new"] {
        set(&mut session, SceneChange { layers: vec![LayerChange { name: "b".into(), text: Some(text.into()), ..Default::default() }], ..Default::default() }).unwrap();
    }
    assert_eq!(now(&session).layers[2].text, "new");
    session.undo().unwrap();
    assert_eq!(now(&session), made, "typing is one step");
    // A group goes with what is in it; one with the same name is replaced.
    let put = layers(json!([{ "name": "b", "kind": "text", "text": "B" }, { "name": "c", "kind": "text", "text": "c" }]));
    set(&mut session, SceneChange { remove: vec!["g".into()], put, backdrop: Some(Some(Paint::Panel)), ..Default::default() }).unwrap();
    let after = now(&session);
    assert_eq!(after.layers.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(), ["B", "c"]);
    assert_eq!(after.backdrop, Some(Paint::Panel));
    // Left out stays, null takes off.
    assert_eq!(serde_json::from_value::<SceneChange>(json!({})).unwrap().backdrop, None);
    assert_eq!(serde_json::from_value::<SceneChange>(json!({ "backdrop": null })).unwrap().backdrop, Some(None));
    assert!(set(&mut session, SceneChange { remove: vec!["zz".into()], ..Default::default() }).unwrap_err().to_string().contains("no layer “zz”"));
    // It is kept with the project as it is.
    let saved = serde_json::to_string(session.project()).unwrap();
    assert_eq!(&serde_json::from_str::<Project>(&saved).unwrap(), session.project());
}

#[test]
fn what_cant_be_drawn_is_refused_with_why() {
    let wrong = [
        (json!([]), "from 1 to 100 layers"),
        (json!([{ "name": "a", "kind": "rectangle", "width": 10, "fill": "ink" }]), "“a”: it needs a width and a height"),
        (json!([{ "name": "a", "kind": "ellipse", "width": 10, "height": 10 }]), "fill or a stroke"),
        (json!([{ "name": "a", "kind": "text", "text": "a" }, { "name": "a", "kind": "text", "text": "b" }]), "same name"),
        (json!([{ "name": "a", "kind": "text", "text": "a", "group": "g" }, { "name": "g", "kind": "group" }]), "no group “g” before it"),
        (json!([{ "name": "g", "kind": "group", "group": "g" }]), "no group “g” before it"),
        (json!([{ "name": "a", "kind": "path", "path": "over there", "stroke": "ink" }]), "path can't be read"),
        (json!([{ "name": "a", "kind": "path", "path": "M 0 0", "stroke": "ink" }]), "a line or curve"),
        (json!([{ "name": "a", "kind": "text", "text": "a", "opacity": 2 }]), "opacity has to be from 0 to 1"),
        (json!([{ "name": "a", "kind": "text", "text": "a", "keys": { "x": [{ "at": 2, "value": 0 }, { "at": 1, "value": 0 }] } }]), "keys of its x have to be in order"),
        (json!([{ "name": "a", "kind": "text", "text": "a", "keys": { "number": [{ "at": 2, "value": 0 }] } }]), "no {n}"),
        (json!([{ "name": "a", "kind": "picture", "width": 10 }]), "media id"),
    ];
    for (of, why) in wrong {
        let refused = scene(of).check().unwrap_err();
        assert!(refused.contains(why), "{refused}");
    }
    for typo in [json!([{ "name": "a", "kind": "text", "colour": "ink" }]), json!([{ "name": "a", "kind": "text", "fill": "orange" }])] {
        assert!(serde_json::from_value::<Vec<SceneLayer>>(typo).is_err());
    }
    // One that isn't a still image, or isn't there.
    let mut session = Session::default();
    let made = scene(json!([{ "name": "a", "kind": "picture", "media": 99, "width": 10 }]));
    assert!(session.edit(&Edit::AddScene { at: 0.0, length: 1.0, scene: Box::new(made), cue: None }).is_err());
}

/// A scene with some of everything, moving.
fn busy() -> Scene {
    let mut of = vec![json!({ "name": "line", "kind": "path", "path": "M -700 0 C -300 -300 300 300 700 0", "stroke": "ink", "line": 8, "arrow": true, "keys": { "drawn": [{ "at": 0, "value": 0 }, { "at": 1.2, "value": 1 }] } })];
    for i in 0..20 {
        let (x, start) = (-700 + 70 * i, f64::from(i) * 0.04);
        of.push(json!({ "name": format!("dot {i}"), "kind": "ellipse", "width": 50, "height": 50, "x": x, "fill": "accent", "keys": { "y": [{ "at": start, "value": 400 }, { "at": start + 0.6, "value": -200 }], "opacity": [{ "at": start, "value": 0 }, { "at": start + 0.3, "value": 1 }] } }));
    }
    of.push(json!({ "name": "count", "kind": "text", "text": "{n,} words", "size": 130, "y": 250, "keys": { "number": [{ "at": 0, "value": 0 }, { "at": 1.4, "value": 12500 }] } }));
    Scene { backdrop: Some(Paint::Panel), motion: Motion::Calm, ..scene(json!(of)) }
}

#[test]
fn an_export_has_the_frames_the_preview_shows() {
    let session = with_scene(busy(), 1.5);
    let project = Arc::new(session.project().clone());
    let out: PathBuf = std::env::temp_dir().join(format!("montague-scene-{}.mp4", std::process::id()));
    export(project.clone(), &out, &Options::default(), &mut |_| true).unwrap();
    let (mut media, _) = Media::open(&out).unwrap();
    for n in 0..45 {
        let frame = media.next_frame().unwrap().expect("a frame").frame;
        let shown = composed(&project, f64::from(n) / 30.0);
        let (mut sum, mut count) = (0.0, 0.0);
        for y in (0..WIDE.1 as usize).step_by(2) {
            for x in (0..WIDE.0 as usize).step_by(2) {
                let p = &shown.data[(y * WIDE.0 as usize + x) * 4..][..3];
                let luma = 16.0 + 219.0 / 255.0 * (0.0722 * f64::from(p[0]) + 0.7152 * f64::from(p[1]) + 0.2126 * f64::from(p[2]));
                sum += (luma - f64::from(frame.data(0)[y * frame.stride(0) + x])).abs();
                count += 1.0;
            }
        }
        assert!(sum / count < 1.5, "frame {n}: {} apart on average", sum / count);
    }
    let _ = std::fs::remove_file(&out);
}

/// `cargo test --release --test scenes -- --ignored --nocapture speed`
#[test]
#[ignore = "measures"]
fn speed_of_drawing() {
    for (name, frame) in [("1080p", (1920, 1080)), ("4K", (3840, 2160))] {
        let laid = scenes::lay_out(&busy(), &Default::default(), &Default::default(), frame);
        let mut times: Vec<f64> = (0..90)
            .map(|i| {
                let pose = laid.pose(OnScreen { since: f64::from(i) / 60.0, until: 5.0, comes: true, goes: true });
                let started = Instant::now();
                laid.draw(&pose, 1.0);
                started.elapsed().as_secs_f64() * 1e3
            })
            .collect();
        times.sort_by(f64::total_cmp);
        println!("{name}: median {:.1} ms, slowest {:.1} ms", times[45], times[89]);
    }
}
