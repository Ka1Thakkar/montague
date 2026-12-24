//! Headless tests of cards: how they come on, stay and go off, that cutting
//! and exporting them changes nothing about that, and that what they say
//! fits. They use whatever fonts the computer has, so they look at where
//! there is ink, not at its shape.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use montague_lib::export::{Options, export};
use montague_lib::preview::VideoFrame;
use montague_lib::preview::cards::{self, Laid};
use montague_lib::preview::decode::Media;
use montague_lib::preview::renderer::{Compositor, Image};
use montague_lib::preview::timeline_video::TimelineVideo;
use montague_lib::project::edit::Edge;
use montague_lib::project::session::{Edit, NewTransition, PlacementChange, Session};
use montague_lib::project::{Card, CardChange, Clip, Motion, OnScreen, Project, Template, TransitionKind};

const WIDE: (u32, u32) = (1280, 720);
const TALL: (u32, u32) = (720, 1280);
/// Well after coming on, and well before going off.
const RESTING: OnScreen = OnScreen { since: 50.0, until: 50.0, comes: true, goes: true };

fn card(template: Template, text: &str, detail: &str) -> Card {
    Card { text: text.into(), detail: detail.into(), ..Card::new(template) }
}

fn with_card(template: Template, length: f64, card: CardChange) -> Session {
    let mut session = Session::default();
    session.edit(&Edit::SetFormat { width: WIDE.0, height: WIDE.1, rate: montague_lib::project::Rate { num: 30, den: 1 } }).unwrap();
    session.edit(&Edit::AddCard { at: 0.0, length: Some(length), template, card }).unwrap();
    session
}

fn clips(session: &Session) -> Vec<Clip> {
    session.project().tracks.iter().flat_map(|t| t.clips.clone()).collect()
}

fn composed(project: &Project, t: f64) -> Image {
    let shown = TimelineVideo::new(Arc::new(project.clone())).seek(t, &|| false).unwrap().unwrap();
    Compositor::new(project.settings.width, project.settings.height).unwrap().draw(shown.picture).unwrap()
}

/// How much light there is in it.
fn light(image: &Image) -> u64 {
    image.data.as_chunks::<4>().0.iter().map(|p| u64::from(p[0]) + u64::from(p[1]) + u64::from(p[2])).sum()
}

/// The most any part of two pictures differs.
fn apart(a: &Image, b: &Image) -> u8 {
    a.data.iter().zip(&b.data).map(|(a, b)| a.abs_diff(*b)).max().unwrap()
}

/// The box around what is as bright as letters: left, top, right, bottom.
fn letters(frame: &VideoFrame) -> (u32, u32, u32, u32) {
    let y = &frame.planes[0];
    let a = frame.alpha.as_ref().unwrap();
    let lit = (0..y.height).flat_map(|r| (0..y.width).map(move |c| (c, r))).filter(|&(c, r)| y.data[(r * y.stride + c) as usize] > 150 && a.data[(r * a.stride + c) as usize] > 100);
    lit.fold((u32::MAX, u32::MAX, 0, 0), |f, (c, r)| (f.0.min(c), f.1.min(r), f.2.max(c), f.3.max(r)))
}

fn at_rest(laid: &Laid) -> Arc<VideoFrame> {
    laid.draw(laid.pose(RESTING), 1.0)
}

#[test]
fn what_a_card_says_fits_whatever_its_length_and_shape() {
    let long = "A year later I had four hundred lines, and I remembered the books ".repeat(5);
    let said = ["Hi", "Read more. Forget less.", "Donaudampfschifffahrtsgesellschaftskapitänsmütze", "One\nTwo\nThree\nFour\nFive\nSix\nSeven\nEight\nNine\nTen\nEleven", &long];
    for frame in [WIDE, TALL, (1000, 1000)] {
        for text in said {
            let laid = cards::lay_out(&card(Template::Text, text, "").clamped(), frame);
            let (left, top, right, bottom) = letters(&at_rest(&laid));
            assert!(left as f64 > 0.05 * f64::from(frame.0) && f64::from(right) < 0.95 * f64::from(frame.0), "{text:.20} across {frame:?}: {left} to {right}");
            assert!(top as f64 > 0.05 * f64::from(frame.1) && f64::from(bottom) < 0.95 * f64::from(frame.1), "{text:.20} down {frame:?}: {top} to {bottom}");
        }
        for (name, detail) in [("Maya", ""), ("Maya Rao", "Reads forty books a year"), (&long[..], &long[..]), (said[2], said[2])] {
            let laid = cards::lay_out(&card(Template::Name, name, detail).clamped(), frame);
            let place = laid.place();
            assert!((place.x + 0.5 - place.width / 2.0 - 0.06).abs() < 1e-6, "its left stays put: {place:?}");
            assert!(place.x + place.width / 2.0 < 0.5 && place.height < 0.5 && place.y + place.height / 2.0 < 0.45, "{name:.20} in {frame:?}: {place:?}");
            // The letters are inside the panel, in the middle of the drawing.
            let drawn = at_rest(&laid);
            let (w, h) = (f64::from(drawn.planes[0].width), f64::from(drawn.planes[0].height));
            let (pw, ph) = (place.width * f64::from(frame.0), place.height * f64::from(frame.1));
            let (left, top, right, bottom) = letters(&drawn);
            assert!(f64::from(left) >= (w - pw) / 2.0 - 2.0 && f64::from(right) <= (w + pw) / 2.0 + 2.0, "{name:.20} in {frame:?}");
            assert!(f64::from(top) >= (h - ph) / 2.0 - 2.0 && f64::from(bottom) <= (h + ph) / 2.0 + 2.0, "{name:.20} in {frame:?}");
        }
    }
}

#[test]
fn an_empty_card_draws() {
    for template in [Template::Text, Template::Name] {
        for frame in [WIDE, (2, 2)] {
            let laid = cards::lay_out(&card(template, " \n ", ""), frame);
            assert!(laid.place().width.is_finite());
            at_rest(&laid);
        }
    }
}

#[test]
fn a_card_comes_on_stays_and_goes_off() {
    for template in [Template::Text, Template::Name] {
        let session = with_card(template, 4.0, CardChange::default());
        let at = |t: f64| light(&composed(session.project(), t));
        let (first, coming, there, going, last) = (at(0.0), at(0.3), at(2.0), at(3.8), at(119.0 / 30.0));
        assert!(first < there / 4 && first < coming && coming < there, "{template:?}: {first}, {coming}, {there}");
        assert!(there > going && going > last && last < there / 4, "{template:?}: {there}, {going}, {last}");
    }
}

#[test]
fn without_motion_it_is_there_all_at_once() {
    let session = with_card(Template::Name, 1.0, CardChange { motion: Some(Motion::None), ..Default::default() });
    let there = composed(session.project(), 0.5);
    for t in [0.0, 29.0 / 30.0] {
        assert_eq!(apart(&composed(session.project(), t), &there), 0, "at {t}");
    }
}

#[test]
fn trimming_changes_how_long_it_stays_not_how_it_moves() {
    let long = with_card(Template::Text, 8.0, CardChange::default());
    let short = with_card(Template::Text, 3.0, CardChange::default());
    for t in [0.1, 0.4, 0.9] {
        assert_eq!(apart(&composed(long.project(), t), &composed(short.project(), t)), 0, "coming on, at {t}");
        let (a, b) = (composed(long.project(), 8.0 - t), composed(short.project(), 3.0 - t));
        assert_eq!(apart(&a, &b), 0, "going off, {t} before the end");
    }
    // Too short for both, it still gets all the way on.
    for motion in [Motion::Calm, Motion::Snappy] {
        let laid = cards::lay_out(&Card { motion, ..card(Template::Text, "Four words of it", "") }, WIDE);
        let most = (0..10).map(|i| f64::from(i) / 30.0 + 1.0 / 60.0).map(|t| laid.pose(OnScreen { since: t, until: 1.0 / 3.0 - t, comes: true, goes: true }));
        let light = |p| laid.draw(p, 0.25).planes[0].data.iter().map(|&v| u64::from(v)).sum::<u64>();
        let whole = light(laid.pose(RESTING));
        assert!(most.map(light).max().unwrap() * 10 > whole * 8, "{motion:?}");
    }
}

#[test]
fn a_card_that_is_cut_in_two_plays_straight_through() {
    for template in [Template::Text, Template::Name] {
        let whole = with_card(template, 4.0, CardChange::default());
        let mut cut = with_card(template, 4.0, CardChange::default());
        // While it comes on, while it stays, and as it goes off.
        for at in [0.3, 2.0, 3.8] {
            let clips = clips(&cut).iter().map(|c| c.id).collect();
            cut.edit(&Edit::Split { at, clips }).unwrap();
        }
        assert_eq!(clips(&cut).len(), 4);
        for frame in [0, 5, 8, 9, 10, 30, 59, 60, 61, 112, 114, 118] {
            let t = f64::from(frame) / 30.0;
            assert_eq!(apart(&composed(whole.project(), t), &composed(cut.project(), t)), 0, "{template:?} at frame {frame}");
        }
        // What is left goes off at its own end.
        let last = clips(&cut)[2..].iter().map(|c| c.id).collect();
        cut.edit(&Edit::Delete { clips: last, ripple: false }).unwrap();
        assert!(light(&composed(cut.project(), 59.0 / 30.0)) < light(&composed(cut.project(), 1.4)) / 4);
    }
}

#[test]
fn two_different_cards_in_a_row_each_come_and_go() {
    let mut session = with_card(Template::Text, 2.0, CardChange::default());
    let first = clips(&session)[0].id;
    session.edit(&Edit::Split { at: 1.0, clips: vec![first] }).unwrap();
    session.edit(&Edit::SetCard { clips: vec![first], change: CardChange { text: Some("Another".into()), ..Default::default() } }).unwrap();
    let there = light(&composed(session.project(), 0.5));
    for t in [29.0 / 30.0, 1.0] {
        assert!(light(&composed(session.project(), t)) < there / 2, "at {t}");
    }
}

#[test]
fn a_transition_takes_the_place_of_its_own_motion() {
    let mut session = with_card(Template::Name, 4.0, CardChange::default());
    let clip = clips(&session)[0].id;
    let new = NewTransition { kind: TransitionKind::Wipe, length: Some(0.1), direction: Default::default(), color: None };
    session.edit(&Edit::SetTransition { clips: vec![clip], edge: Edge::Start, transition: Some(new) }).unwrap();
    let there = composed(session.project(), 2.0);
    assert_eq!(apart(&composed(session.project(), 0.2), &there), 0, "all there once wiped on");
    assert!(light(&composed(session.project(), 119.0 / 30.0)) < light(&there) / 4, "and goes off by itself");
}

#[test]
fn a_name_is_low_on_the_left_in_either_shape_and_moves_from_there() {
    let mut session = with_card(Template::Name, 4.0, CardChange::default());
    let lit = |s: &Session| {
        let image = composed(s.project(), 2.0);
        let (w, h) = (image.width, image.height);
        let all = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).filter(|&(x, y)| image.data[((y * w + x) * 4 + 1) as usize] > 200);
        let f = all.fold((u32::MAX, u32::MAX, 0, 0), |f, (x, y)| (f.0.min(x), f.1.min(y), f.2.max(x), f.3.max(y)));
        [f64::from(f.0) / f64::from(w), f64::from(f.1) / f64::from(h), f64::from(f.2) / f64::from(w), f64::from(f.3) / f64::from(h)]
    };
    let [left, top, right, bottom] = lit(&session);
    assert!((0.05..0.12).contains(&left) && right < 0.5 && top > 0.7 && bottom < 0.92, "{left} {top} {right} {bottom}");
    let clip = clips(&session)[0].id;
    session.edit(&Edit::Place { clips: vec![clip], change: PlacementChange { x: Some(0.25), ..Default::default() }, reset: false, at: None }).unwrap();
    let moved = lit(&session);
    assert!((moved[0] - left - 0.25).abs() < 0.01 && (moved[1] - top).abs() < 0.01, "{moved:?}");
    session.edit(&Edit::Place { clips: vec![clip], change: PlacementChange::default(), reset: true, at: None }).unwrap();
    session.edit(&Edit::SetFormat { width: TALL.0, height: TALL.1, rate: montague_lib::project::Rate { num: 30, den: 1 } }).unwrap();
    let [left, top, right, bottom] = lit(&session);
    assert!((0.05..0.15).contains(&left) && right < 0.95 && top > 0.6 && bottom < 0.77, "tall: {left} {top} {right} {bottom}");
}

#[test]
fn a_card_is_drawn_again_only_while_it_moves() {
    let session = with_card(Template::Text, 4.0, CardChange::default());
    let mut video = TimelineVideo::new(Arc::new(session.project().clone()));
    let mut drawn = |t: f64| video.seek(t, &|| false).unwrap().unwrap().decoded;
    assert_eq!((drawn(0.2), drawn(0.3)), (1, 1), "coming on");
    assert_eq!((drawn(2.0), drawn(2.1), drawn(3.0)), (1, 0, 0), "staying");
    assert_eq!(drawn(3.9), 1, "going off");
}

#[test]
fn what_is_typed_into_a_card_is_one_undo_step() {
    let mut session = with_card(Template::Name, 4.0, CardChange::default());
    let clip = clips(&session)[0].id;
    let set = |s: &mut Session, change: CardChange| s.edit(&Edit::SetCard { clips: vec![clip], change });
    for text in ["M", "Ma", "Maya"] {
        set(&mut session, CardChange { text: Some(text.into()), ..Default::default() }).unwrap();
    }
    set(&mut session, CardChange { motion: Some(Motion::Snappy), ..Default::default() }).unwrap();
    let now = clips(&session)[0].card.clone().unwrap();
    assert_eq!((now.text.as_str(), now.detail.as_str(), now.motion), ("Maya", "What they do", Motion::Snappy));
    session.undo().unwrap();
    assert_eq!(clips(&session)[0].card.as_ref().unwrap().motion, Motion::Calm);
    session.undo().unwrap();
    assert_eq!(clips(&session)[0].card, Some(Card::new(Template::Name)));

    let long = CardChange { text: Some("é".repeat(Card::LONGEST + 9)), ..Default::default() };
    set(&mut session, long).unwrap();
    assert_eq!(clips(&session)[0].card.as_ref().unwrap().text.chars().count(), Card::LONGEST);
    // It is kept with the project as it is.
    let saved = serde_json::to_string(session.project()).unwrap();
    assert_eq!(&serde_json::from_str::<Project>(&saved).unwrap(), session.project());

    let mut titled = Session::default();
    titled.edit(&Edit::AddTitle { at: 0.0, length: None, style: Default::default(), title: Default::default(), change: Default::default() }).unwrap();
    let title = clips(&titled)[0].id;
    assert!(titled.edit(&Edit::SetCard { clips: vec![title], change: CardChange::default() }).is_err(), "a title isn't a card");
}

#[test]
fn an_export_has_the_frames_the_preview_shows() {
    for (i, template) in [Template::Text, Template::Name].into_iter().enumerate() {
        let session = with_card(template, 1.5, CardChange::default());
        let project = Arc::new(session.project().clone());
        let out: PathBuf = std::env::temp_dir().join(format!("montague-cards-{}-{i}.mp4", std::process::id()));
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
            assert!(sum / count < 1.5, "{template:?} frame {n}: {} apart on average", sum / count);
        }
        let _ = std::fs::remove_file(&out);
    }
}

/// Writes cards as pictures to look at, when `MONTAGUE_CARDS_OUT` names a
/// folder, and says how long drawing them takes.
#[test]
#[ignore = "writes pictures to look at"]
fn pictures_of_cards() {
    let Ok(dir) = std::env::var("MONTAGUE_CARDS_OUT") else { return };
    let long = "A year later I had four hundred lines, and I remembered every one of the books they came from";
    let said = [
        ("text", card(Template::Text, "Read more. Forget less.", "")),
        ("text-long", card(Template::Text, long, "")),
        ("name", card(Template::Name, "Maya Rao", "Reads forty books a year")),
        ("name-long", card(Template::Name, "Dr. Maya Annapurna Rao-Fitzgerald", "Professor of comparative literature and author of eleven books")),
    ];
    for (shape, frame) in [("wide", (1920, 1080)), ("tall", (1080, 1920)), ("4k", (3840, 2160))] {
        for (name, card) in &said {
            let started = Instant::now();
            let laid = cards::lay_out(card, frame);
            let laying = started.elapsed();
            let mut times = Vec::new();
            for i in 0..40 {
                let pose = laid.pose(OnScreen { since: f64::from(i) / 30.0, until: 50.0, comes: true, goes: true });
                let started = Instant::now();
                laid.draw(pose, 1.0);
                times.push(started.elapsed().as_secs_f64() * 1e3);
            }
            times.sort_by(f64::total_cmp);
            println!("{shape} {name}: laid out in {laying:.1?}; drawn in {:.1} ms, at most {:.1}", times[20], times[39]);
        }
        if shape == "4k" {
            continue;
        }
        for (name, card) in &said {
            let mut session = Session::default();
            session.edit(&Edit::SetFormat { width: frame.0, height: frame.1, rate: montague_lib::project::Rate { num: 30, den: 1 } }).unwrap();
            let change = CardChange { text: Some(card.text.clone()), detail: Some(card.detail.clone()), motion: None };
            session.edit(&Edit::AddCard { at: 0.0, length: None, template: card.template, card: change }).unwrap();
            for (when, t) in [("coming", 0.3), ("there", 2.0)] {
                let shown = TimelineVideo::new(Arc::new(session.project().clone())).seek(t, &|| false).unwrap().unwrap();
                let black = VideoFrame::black(f64::from(frame.0) / f64::from(frame.1));
                let grey = VideoFrame { planes: black.planes.map(|mut p| { p.data.fill(130); p }), ..VideoFrame::black(f64::from(frame.0) / f64::from(frame.1)) };
                let mut layers = shown.picture.layers.clone();
                layers.insert(0, montague_lib::preview::Layer { frame: Arc::new(grey), placement: Default::default(), own_size: None, look: Default::default(), effect: Default::default() });
                let image = Compositor::new(frame.0, frame.1).unwrap().draw(Arc::new(montague_lib::preview::Picture { layers, aspect: f64::from(frame.0) / f64::from(frame.1) })).unwrap();
                let mut ppm = format!("P6 {} {} 255\n", image.width, image.height).into_bytes();
                ppm.extend(image.data.as_chunks::<4>().0.iter().flat_map(|p| [p[2], p[1], p[0]]));
                std::fs::write(PathBuf::from(&dir).join(format!("{shape}-{name}-{when}.ppm")), ppm).unwrap();
            }
        }
    }
}
