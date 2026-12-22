//! Headless tests of transitions: where they go as clips are edited, and
//! what they look like, between cards of one colour.

use std::sync::Arc;

use montague_lib::preview::renderer::{Compositor, Image};
use montague_lib::preview::timeline_video::TimelineVideo;
use montague_lib::project::edit::Edge;
use montague_lib::project::session::{Edit, NewTransition, PlacementChange, Session};
use montague_lib::project::{Clip, ClipId, Color, Direction, Time, TitleChange, TitleStyle, Transition, TransitionKind};

const RED: Color = Color::new(200, 0, 0, 255);
const BLUE: Color = Color::new(0, 0, 200, 255);

fn secs(s: f64) -> Time {
    Time::from_secs_f64(s)
}

/// A session with cards of these colours on one track, each 2 s long and
/// `gap` seconds after the last, and their ids.
fn cards(colors: &[Color], gap: f64, scale: f64) -> (Session, Vec<ClipId>) {
    let mut session = Session::default();
    for (i, &color) in colors.iter().enumerate() {
        let title = Box::new(TitleChange { text: Some(String::new()), background: Some(color), ..Default::default() });
        let change = PlacementChange { scale: Some(scale), ..Default::default() };
        session.edit(&Edit::AddTitle { at: i as f64 * (2.0 + gap), length: Some(2.0), style: TitleStyle::Card, title, change }).unwrap();
    }
    let ids = clips(&session).iter().map(|c| c.id).collect();
    (session, ids)
}

fn clips(session: &Session) -> &[Clip] {
    &session.project().tracks.iter().find(|t| !t.clips.is_empty()).unwrap().clips
}

fn set(session: &mut Session, clip: ClipId, edge: Edge, kind: TransitionKind, direction: Direction) {
    let transition = Some(NewTransition { kind, length: Some(1.0), direction, color: Some(Color::new(255, 255, 255, 255)) });
    session.edit(&Edit::SetTransition { clips: vec![clip], edge, transition }).unwrap();
}

fn picture(session: &Session, t: f64) -> Image {
    let shown = TimelineVideo::new(Arc::new(session.project().clone())).seek(t, &|| false).unwrap().unwrap();
    Compositor::new(160, 90).expect("a GPU adapter, or a software one").draw(shown.picture).unwrap()
}

fn near(image: &Image, (x, y): (u32, u32), want: [u8; 3], what: &str) {
    let i = ((y * image.width + x) * 4) as usize;
    let got = [image.data[i + 2], image.data[i + 1], image.data[i]];
    assert!(got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 7), "{what}: got {got:?}, want {want:?}");
}

const MIDDLE: (u32, u32) = (80, 45);

#[test]
fn pictures_dissolve_without_what_is_below_showing() {
    // At full size, and as small pictures that don't cover the frame.
    for scale in [1.0, 0.5] {
        let (mut s, ids) = cards(&[RED, BLUE], 0.0, scale);
        set(&mut s, ids[1], Edge::Start, TransitionKind::Dissolve, Direction::Left);
        near(&picture(&s, 1.4), MIDDLE, [200, 0, 0], "before it");
        // Frame 60 is a half frame past the middle of 30.
        near(&picture(&s, 2.0), MIDDLE, [97, 0, 103], "half way");
        near(&picture(&s, 2.5), MIDDLE, [0, 0, 200], "after it");
    }
}

#[test]
fn dips_wipes_and_pushes_look_like_it() {
    let (mut s, ids) = cards(&[RED, BLUE], 0.0, 1.0);
    set(&mut s, ids[0], Edge::End, TransitionKind::Dip, Direction::Left);
    near(&picture(&s, 1.7), MIDDLE, [224, 107, 107], "on the way to white");
    near(&picture(&s, 2.0), MIDDLE, [247, 247, 253], "white at the cut");

    // A quarter of the way: 7.5 of 30 frames is between frames 52 and 53.
    let quarter = 1.5 + 7.0 / 30.0;
    for (direction, new, old) in [
        (Direction::Right, (30, 45), (50, 45)),
        (Direction::Left, (130, 45), (110, 45)),
        (Direction::Down, (80, 15), (80, 30)),
        (Direction::Up, (80, 75), (80, 60)),
    ] {
        set(&mut s, ids[1], Edge::Start, TransitionKind::Wipe, direction);
        let image = picture(&s, quarter);
        near(&image, new, [0, 0, 200], &format!("behind the edge going {direction:?}"));
        near(&image, old, [200, 0, 0], &format!("ahead of the edge going {direction:?}"));
        // It eases, so it is only a sixth of the way.
        set(&mut s, ids[1], Edge::Start, TransitionKind::Push, direction);
        let image = picture(&s, quarter);
        let edge = match direction {
            Direction::Right => (10, 45),
            Direction::Left => (150, 45),
            Direction::Down => (80, 5),
            Direction::Up => (80, 85),
        };
        near(&image, edge, [0, 0, 200], &format!("pushed in going {direction:?}"));
        near(&image, old, [200, 0, 0], &format!("being pushed out going {direction:?}"));
    }
}

#[test]
fn a_clip_on_its_own_fades_from_and_to_what_is_below() {
    let (mut s, ids) = cards(&[RED, BLUE], 1.0, 1.0);
    set(&mut s, ids[0], Edge::Start, TransitionKind::Dissolve, Direction::Left);
    set(&mut s, ids[0], Edge::End, TransitionKind::Dissolve, Direction::Left);
    near(&picture(&s, 0.5), MIDDLE, [103, 0, 0], "coming on");
    near(&picture(&s, 1.0), MIDDLE, [200, 0, 0], "on");
    near(&picture(&s, 1.5), MIDDLE, [97, 0, 0], "going off");
    near(&picture(&s, 2.5), MIDDLE, [0, 0, 0], "gone");
}

#[test]
fn a_cut_has_one_transition_set_from_either_side() {
    let (mut s, ids) = cards(&[RED, BLUE], 0.0, 1.0);
    set(&mut s, ids[0], Edge::End, TransitionKind::Dissolve, Direction::Left);
    assert!(clips(&s)[0].exit.is_none() && clips(&s)[1].enter.is_some());
    let track = |s: &Session| s.project().tracks.iter().find(|t| !t.clips.is_empty()).unwrap().clone();
    let (leaving, entering) = (track(&s).leaving(0).unwrap(), track(&s).entering(1).unwrap());
    assert_eq!((leaving.from, leaving.to, leaving.across), (secs(1.5), secs(2.5), true));
    assert_eq!((entering.from, entering.to), (leaving.from, leaving.to));
    s.edit(&Edit::SetTransition { clips: vec![ids[1]], edge: Edge::Start, transition: None }).unwrap();
    assert!(clips(&s).iter().all(|c| c.enter.is_none() && c.exit.is_none()));
    s.undo().unwrap();
    assert!(clips(&s)[1].enter.is_some());

    // It never takes more than half a clip, and grows back with it.
    s.edit(&Edit::Trim { clip: ids[1], edge: Edge::End, to: 2.4 }).unwrap();
    assert_eq!(track(&s).entering(1).map(|p| (p.from, p.to)), Some((secs(1.8), secs(2.2))));
    // With a gap before it, it comes on by itself.
    s.edit(&Edit::Move { clips: vec![ids[1]], by: 1.0, track: None }).unwrap();
    assert_eq!(track(&s).entering(1).map(|p| (p.from, p.to, p.across)), Some((secs(3.0), secs(3.2), false)));
    assert!(track(&s).leaving(0).is_none());
}

#[test]
fn splits_and_cuts_keep_transitions_at_the_ends_they_were_on() {
    let (mut s, ids) = cards(&[RED], 0.0, 1.0);
    set(&mut s, ids[0], Edge::Start, TransitionKind::Dissolve, Direction::Left);
    set(&mut s, ids[0], Edge::End, TransitionKind::Dip, Direction::Left);
    s.edit(&Edit::Split { at: 1.0, clips: vec![] }).unwrap();
    let kinds = |s: &Session| -> Vec<_> { clips(s).iter().map(|c| (c.enter.map(|t| t.kind), c.exit.map(|t| t.kind))).collect() };
    assert_eq!(kinds(&s), [(Some(TransitionKind::Dissolve), None), (None, Some(TransitionKind::Dip))]);
}

#[test]
fn lengths_that_make_no_sense_are_refused_or_reined_in() {
    let (mut s, ids) = cards(&[RED], 0.0, 1.0);
    let mut ask = |length: f64| {
        let transition = Some(NewTransition { kind: TransitionKind::Dissolve, length: Some(length), direction: Direction::Left, color: None });
        s.edit(&Edit::SetTransition { clips: ids.clone(), edge: Edge::Start, transition }).map(|()| clips(&s)[0].enter.unwrap().length)
    };
    assert!(ask(f64::NAN).is_err());
    assert_eq!(ask(1e9).unwrap(), Transition::LONGEST);
    assert_eq!(ask(-1.0).unwrap(), s.project().settings.rate.frame());
}
