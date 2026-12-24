//! Headless tests of keyframes: how values change between them, and that
//! they stay with what is on screen however the clip is cut.

use std::path::PathBuf;

use montague_lib::project::changeset::Intent;
use montague_lib::project::edit::Edge;
use montague_lib::project::session::{Animation, Edit, NewKey, PlacementChange, Probe, Session, SessionError};
use montague_lib::project::{Clip, ClipId, Ease, GradeChange, Key, Prop, Time, TitleStyle, TrackKind};

fn video(secs: f64) -> Probe {
    Probe {
        path: PathBuf::from("/media/a.mp4"),
        duration: Time::from_secs_f64(secs),
        has_video: true,
        has_audio: true,
        width: 1280,
        height: 720,
        fps: 25.0,
        still: false,
        aspect: 16.0 / 9.0,
    }
}

fn secs(s: f64) -> Time {
    Time::from_secs_f64(s)
}

/// A 10 second clip at 25 frames a second.
fn session() -> (Session, ClipId) {
    let mut s = Session::default();
    s.import(&[video(10.0)]).unwrap();
    let id = clips(&s)[0].id;
    (s, id)
}

fn clips(s: &Session) -> Vec<Clip> {
    s.project().tracks.iter().filter(|t| t.kind == TrackKind::Video).flat_map(|t| t.clips.clone()).collect()
}

fn animate(clip: ClipId, prop: Prop, ease: Ease, keys: &[(f64, f64)]) -> Edit {
    let keys = keys.iter().map(|&(at, value)| NewKey { at, value, ease }).collect();
    Edit::Animate { clips: vec![clip], changes: vec![Animation { prop, keys }] }
}

fn place(clip: ClipId, change: PlacementChange, at: Option<f64>) -> Edit {
    Edit::Place { clips: vec![clip], change, reset: false, at }
}

/// The size of the picture at timeline second `t`.
fn scale(s: &Session, t: f64) -> f64 {
    clips(s).iter().find(|c| c.start <= secs(t) && secs(t) < c.end()).unwrap().posed(secs(t)).placement.scale
}

/// Its size every half second, and what the media shows then.
fn sizes(s: &Session) -> Vec<(f64, f64)> {
    clips(s)
        .iter()
        .flat_map(|c| (0..40).map(|i| secs(f64::from(i) * 0.25)).filter_map(|t| c.source_at(t).map(|m| (m.as_secs_f64(), c.posed(t).placement.scale))))
        .collect()
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

#[test]
fn values_go_from_one_keyframe_to_the_next() {
    let (mut s, id) = session();
    for (ease, quarter) in [(Ease::Linear, 1.25), (Ease::Smooth, 1.15625), (Ease::In, 1.0625), (Ease::Out, 1.4375), (Ease::Hold, 1.0)] {
        s.edit(&animate(id, Prop::Scale, ease, &[(2.0, 1.0), (6.0, 2.0)])).unwrap();
        assert!(near(scale(&s, 0.0), 1.0) && near(scale(&s, 2.0), 1.0), "{ease:?} before");
        assert!(near(scale(&s, 3.0), quarter), "{ease:?}: {}", scale(&s, 3.0));
        assert!(near(scale(&s, 6.0), 2.0) && near(scale(&s, 9.0), 2.0), "{ease:?} after");
    }
    s.edit(&animate(id, Prop::Scale, Ease::Linear, &[])).unwrap();
    assert!(clips(&s)[0].keys.is_empty());
    s.undo().unwrap();
    assert!(near(scale(&s, 9.0), 2.0));
}

#[test]
fn changing_something_with_keyframes_adds_one_at_the_playhead() {
    let (mut s, id) = session();
    let size = |scale: f64| PlacementChange { scale: Some(scale), x: Some(0.1), ..Default::default() };
    s.edit(&Edit::Key { clips: vec![id], props: vec![Prop::Scale], at: 1.0, on: None }).unwrap();
    s.edit(&place(id, size(2.0), Some(3.0))).unwrap();
    let c = clips(&s)[0].clone();
    assert_eq!(c.keys.of(Prop::Scale).iter().map(|k| (k.at, k.value)).collect::<Vec<_>>(), [(secs(1.0), 1.0), (secs(3.0), 2.0)]);
    assert_eq!(c.placement.x, 0.1, "what has none is just set");
    assert!(!c.keys.has(Prop::X));
    // On one already there, it changes it.
    s.edit(&place(id, size(3.0), Some(3.01))).unwrap();
    assert_eq!(clips(&s)[0].keys.of(Prop::Scale).len(), 2);
    assert!(near(scale(&s, 5.0), 3.0));
    // One part way keeps the picture as it was there.
    let before = scale(&s, 2.0);
    s.edit(&Edit::Key { clips: vec![id], props: vec![Prop::Scale], at: 2.0, on: Some(true) }).unwrap();
    assert!(near(scale(&s, 2.0), before));
    assert_eq!(clips(&s)[0].keys.of(Prop::Scale).len(), 3);
    s.edit(&Edit::Key { clips: vec![id], props: vec![Prop::Scale], at: 2.0, on: None }).unwrap();
    assert_eq!(clips(&s)[0].keys.of(Prop::Scale).len(), 2);
    // With no playhead given, it stops changing.
    s.edit(&place(id, size(1.5), None)).unwrap();
    assert!(clips(&s)[0].keys.is_empty() && near(scale(&s, 5.0), 1.5));
    s.project().validate().unwrap();
}

#[test]
fn taking_the_last_keyframes_away_leaves_the_picture_as_it_is_there() {
    let (mut s, id) = session();
    s.edit(&animate(id, Prop::Scale, Ease::Linear, &[(2.0, 1.0), (6.0, 2.0)])).unwrap();
    s.edit(&Edit::Unkey { clips: vec![id], props: vec![Prop::Scale, Prop::X], at: 4.0 }).unwrap();
    assert!(clips(&s)[0].keys.is_empty());
    assert!(near(scale(&s, 0.0), 1.5));
    s.undo().unwrap();
    // A reset takes them too, but only the picture's.
    s.edit(&animate(id, Prop::Gain, Ease::Linear, &[(0.0, -6.0)])).unwrap();
    s.edit(&Edit::Place { clips: vec![id], change: Default::default(), reset: true, at: Some(1.0) }).unwrap();
    let c = clips(&s)[0].clone();
    assert!(!c.keys.has(Prop::Scale) && c.keys.has(Prop::Gain) && near(c.placement.scale, 1.0));
}

#[test]
fn keyframes_move_and_change_how_they_go_on() {
    let (mut s, id) = session();
    s.edit(&animate(id, Prop::Scale, Ease::Linear, &[(2.0, 1.0), (4.0, 2.0), (6.0, 1.0)])).unwrap();
    s.edit(&animate(id, Prop::X, Ease::Linear, &[(2.0, 0.0), (4.0, 0.5)])).unwrap();
    s.edit(&Edit::MoveKeys { clip: id, from: 4.0, to: 5.0 }).unwrap();
    let at = |s: &Session, p| clips(s)[0].keys.of(p).iter().map(|k| k.at.as_secs_f64()).collect::<Vec<_>>();
    assert_eq!((at(&s, Prop::Scale), at(&s, Prop::X)), (vec![2.0, 5.0, 6.0], vec![2.0, 5.0]));
    // Past another, and onto one; never out of the clip.
    s.edit(&Edit::MoveKeys { clip: id, from: 2.0, to: 5.4 }).unwrap();
    assert_eq!(at(&s, Prop::Scale), [5.0, 5.4, 6.0]);
    s.edit(&Edit::MoveKeys { clip: id, from: 5.4, to: 6.0 }).unwrap();
    assert_eq!(at(&s, Prop::Scale), [5.0, 6.0]);
    s.edit(&Edit::MoveKeys { clip: id, from: 6.0, to: 99.0 }).unwrap();
    assert!(near(at(&s, Prop::Scale)[1], 9.96));
    s.edit(&Edit::Ease { clips: vec![id], at: 5.0, ease: Ease::Hold }).unwrap();
    assert_eq!(clips(&s)[0].keys.of(Prop::Scale).iter().map(|k| k.ease).collect::<Vec<_>>(), [Ease::Hold, Ease::Linear]);
    s.project().validate().unwrap();
}

#[test]
fn cutting_a_clip_changes_nothing_about_how_it_moves() {
    let (mut s, id) = session();
    s.edit(&animate(id, Prop::Scale, Ease::Smooth, &[(2.0, 1.0), (8.0, 2.0)])).unwrap();
    let whole = clips(&s)[0].clone();
    let same = |s: &Session, how: &str| {
        for (m, size) in sizes(s) {
            let want = whole.posed(secs(m)).placement.scale;
            assert!(near(size, want), "{how}: at media {m}, {size} not {want}");
        }
    };
    s.edit(&Edit::Split { at: 4.0, clips: vec![] }).unwrap();
    s.edit(&Edit::Split { at: 6.0, clips: vec![] }).unwrap();
    same(&s, "split");
    let middle = clips(&s)[1].id;
    s.edit(&Edit::Delete { clips: vec![middle], ripple: true }).unwrap();
    same(&s, "cut");
    // Back in one piece, as if it had never been cut.
    let media = clips(&s)[0].media;
    s.edit(&Edit::Restore { media, from: 4.0, to: 6.0, at: None }).unwrap();
    assert_eq!(clips(&s).len(), 1);
    same(&s, "restored");
    // Only some of it back: on its own, but still in step.
    s.edit(&Edit::Split { at: 4.0, clips: vec![] }).unwrap();
    s.edit(&Edit::Split { at: 6.0, clips: vec![] }).unwrap();
    let middle = clips(&s)[1].id;
    s.edit(&Edit::Delete { clips: vec![middle], ripple: true }).unwrap();
    s.edit(&Edit::Restore { media, from: 4.6, to: 5.4, at: None }).unwrap();
    assert_eq!(clips(&s).len(), 3);
    same(&s, "partly restored");
    let first = clips(&s)[0].id;
    s.edit(&Edit::Trim { clip: first, edge: Edge::Start, to: 3.0 }).unwrap();
    same(&s, "trimmed");
    s.project().validate().unwrap();
}

#[test]
fn keyframes_follow_the_speed_and_wait_for_a_freeze() {
    let (mut s, id) = session();
    s.edit(&animate(id, Prop::Scale, Ease::Linear, &[(2.0, 1.0), (6.0, 2.0)])).unwrap();
    s.edit(&Edit::SetSpeed { clips: vec![id], speed: Some(2.0), reverse: None, ripple: true }).unwrap();
    assert!(near(scale(&s, 1.0), 1.0) && near(scale(&s, 2.0), 1.5) && near(scale(&s, 3.0), 2.0));
    s.edit(&Edit::SetSpeed { clips: vec![id], speed: Some(1.0), reverse: None, ripple: true }).unwrap();
    assert!(near(scale(&s, 4.0), 1.5));
    s.edit(&Edit::Freeze { at: 4.0, length: Some(1.0), clip: None }).unwrap();
    assert!(near(scale(&s, 4.0), 1.5) && near(scale(&s, 4.9), 1.5), "held");
    assert!(near(scale(&s, 6.0), 1.75) && near(scale(&s, 7.0), 2.0), "then on");
    s.project().validate().unwrap();
}

/// At twice the speed, one on an odd frame ends up half way between two.
#[test]
fn a_keyframe_between_two_frames_can_still_be_changed() {
    let (mut s, id) = session();
    s.edit(&animate(id, Prop::Scale, Ease::Linear, &[(2.04, 1.0), (6.0, 2.0)])).unwrap();
    s.edit(&Edit::SetSpeed { clips: vec![id], speed: Some(2.0), reverse: None, ripple: true }).unwrap();
    let keys = |s: &Session| clips(s)[0].keys.of(Prop::Scale).to_vec();
    let at = keys(&s)[0].at.as_secs_f64();
    assert!(near(at, 1.02));
    s.edit(&Edit::Ease { clips: vec![id], at, ease: Ease::Hold }).unwrap();
    assert_eq!(keys(&s)[0].ease, Ease::Hold);
    s.edit(&Edit::MoveKeys { clip: id, from: at, to: 1.4 }).unwrap();
    assert!(near(keys(&s)[0].at.as_secs_f64(), 1.4), "moved");
    s.undo();
    s.edit(&Edit::Key { clips: vec![id], props: vec![Prop::Scale], at, on: Some(false) }).unwrap();
    assert_eq!(keys(&s).len(), 1, "removed");
}

#[test]
fn detached_sound_takes_the_volume_with_it() {
    let (mut s, id) = session();
    s.edit(&animate(id, Prop::Scale, Ease::Linear, &[(2.0, 1.0)])).unwrap();
    s.edit(&animate(id, Prop::Gain, Ease::Linear, &[(1.0, 0.0), (2.0, -20.0)])).unwrap();
    s.edit(&Edit::DetachSound { clips: vec![id] }).unwrap();
    let picture = clips(&s)[0].clone();
    let sound = s.project().tracks.iter().find(|t| t.kind == TrackKind::Audio).unwrap().clips[0].clone();
    assert!(picture.keys.has(Prop::Scale) && !picture.keys.has(Prop::Gain));
    assert!(!sound.keys.has(Prop::Scale) && sound.keys.of(Prop::Gain).len() == 2);
}

#[test]
fn only_what_a_clip_has_is_animated() {
    let (mut s, id) = session();
    s.edit(&Edit::AddTitle { at: 0.0, length: Some(2.0), style: TitleStyle::Title, title: Default::default(), change: Default::default() }).unwrap();
    let title = clips(&s).iter().find(|c| c.title.is_some()).unwrap().id;
    let refused = |s: &mut Session, e: Edit| matches!(s.edit(&e), Err(SessionError::Nothing(_)));
    assert!(refused(&mut s, animate(title, Prop::Exposure, Ease::Linear, &[(0.0, 1.0)])));
    assert!(refused(&mut s, animate(title, Prop::Gain, Ease::Linear, &[(0.0, 1.0)])));
    assert!(refused(&mut s, animate(id, Prop::Scale, Ease::Linear, &[(11.0, 1.0)])), "past its end");
    assert!(refused(&mut s, animate(id, Prop::Scale, Ease::Linear, &[(1.0, 1.0), (1.001, 2.0)])), "on one frame");
    assert!(refused(&mut s, animate(id, Prop::Scale, Ease::Linear, &[(1.0, f64::NAN)])));
    s.edit(&animate(title, Prop::X, Ease::Smooth, &[(0.0, -1.0), (0.4, 0.0)])).unwrap();
    s.edit(&animate(id, Prop::Rotation, Ease::Linear, &[(0.0, 0.0), (4.0, 720.0)])).unwrap();
    assert!(near(clips(&s).iter().find(|c| c.id == id).unwrap().posed(secs(1.0)).placement.rotation.abs(), 180.0), "twice round");
    // Colour too, and a change to it with the playhead there.
    let warm = |v| GradeChange { temperature: Some(v), ..Default::default() };
    s.edit(&animate(id, Prop::Temperature, Ease::Linear, &[(0.0, 0.0)])).unwrap();
    s.edit(&Edit::Grade { clips: vec![id], change: warm(0.5), reset: false, at: Some(2.0) }).unwrap();
    assert!(near(clips(&s).iter().find(|c| c.id == id).unwrap().posed(secs(1.0)).grade.temperature, 0.5 * 0.5));
    s.project().validate().unwrap();
}

#[test]
fn agents_propose_them_in_the_clips_own_time() {
    let (mut s, id) = session();
    let set = s.open_changeset("Push in", "agent");
    s.propose(set, "Push in", Intent::Edit { edit: animate(id, Prop::Scale, Ease::Smooth, &[(0.0, 1.0), (2.0, 1.2)]) }).unwrap();
    // The user moves it before saying yes.
    s.edit(&Edit::Move { clips: vec![id], by: 3.0, track: None }).unwrap();
    s.apply_changeset(set, None).unwrap();
    assert!(near(scale(&s, 3.0), 1.0) && near(scale(&s, 5.0), 1.2));
}

#[test]
fn projects_keep_them_and_refuse_broken_ones() {
    let (mut s, id) = session();
    s.edit(&animate(id, Prop::CropLeft, Ease::Hold, &[(1.0, 0.25), (2.0, 0.5)])).unwrap();
    let json = serde_json::to_string(s.project()).unwrap();
    assert!(json.contains(r#""keys":{"cropLeft":[{"at":705600000,"value":0.25,"ease":"hold"}"#), "{json}");
    let back: montague_lib::project::Project = serde_json::from_str(&json).unwrap();
    assert_eq!(&back, s.project());
    for broken in [json.replace("0.25", "7.0"), json.replace("705600000,\"value\"", "1411200000,\"value\"")] {
        assert_ne!(broken, json);
        let project: montague_lib::project::Project = serde_json::from_str(&broken).unwrap();
        assert!(project.validate().is_err());
    }
    let key: Key = serde_json::from_str(r#"{"at":0,"value":1.0}"#).unwrap();
    assert_eq!(key.ease, Ease::Smooth);
}
