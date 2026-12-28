//! Headless tests of a project's several timelines: the full video's and its
//! shorts', which are edited apart and share the media.

use std::path::PathBuf;

use montague_lib::project::changeset::{Intent, Part};
use montague_lib::export::{Format, shorts};
use montague_lib::project::follow::FacePath;
use montague_lib::project::framing::Framing;
use montague_lib::project::session::{Copied, Edit, PlacementChange, Probe, Session, SessionError};
use montague_lib::project::keys::Prop;
use montague_lib::project::{Clip, Project, Rate, ShortId, Time, TitleStyle, TrackKind, store};

fn video(name: &str, secs: f64) -> Probe {
    Probe { path: PathBuf::from(format!("/media/{name}.mp4")), duration: Time::from_secs_f64(secs), has_video: true, has_audio: true, width: 1280, height: 720, fps: 25.0, still: false, aspect: 16.0 / 9.0 }
}

fn add_short(s: &mut Session) -> ShortId {
    s.edit(&Edit::AddShort { name: None }).unwrap();
    s.project().on.expect("a new short opens")
}

fn length(p: &Project) -> f64 {
    p.duration().as_secs_f64()
}

/// The project with the full video's timeline open.
fn home(s: &Session) -> Project {
    let mut p = s.project().clone();
    p.open(None).unwrap();
    p
}

fn dir(name: &str) -> PathBuf {
    std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("montague-timelines-{name}-{}.montague", std::process::id()))
}

#[test]
fn a_short_is_edited_apart_from_the_full_video() {
    let mut s = Session::default();
    s.import(&[video("talk", 20.0)]).unwrap();
    let full = s.project().clone();

    let short = add_short(&mut s);
    let p = s.project();
    assert_eq!((p.settings.width, p.settings.height, p.settings.rate), (1080, 1920, Rate { num: 25, den: 1 }));
    assert_eq!((p.short(short).unwrap().name.as_str(), length(p), p.tracks.len()), ("Short 1", 0.0, 2));

    // The same file again, which doesn't change the short's shape.
    s.import(&[video("talk", 20.0)]).unwrap();
    s.edit(&Edit::Split { at: 5.0, clips: vec![] }).unwrap();
    let first = s.project().tracks[0].clips[0].id;
    s.edit(&Edit::Delete { clips: vec![first], ripple: true }).unwrap();
    let p = s.project();
    p.validate().unwrap();
    assert_eq!((length(p), p.settings.width, p.media.len()), (15.0, 1080, 1));

    let now = home(&s);
    assert_eq!((&now.tracks, &now.settings), (&full.tracks, &full.settings), "none of it touched the full video");
    // Nor can its clips be edited from here.
    let theirs = full.tracks[0].clips[0].id;
    let _ = s.edit(&Edit::Delete { clips: vec![theirs], ripple: false });
    assert_eq!(home(&s).tracks, full.tracks);
}

#[test]
fn undo_opens_the_timeline_it_changes() {
    let mut s = Session::default();
    s.import(&[video("talk", 20.0)]).unwrap();
    let short = add_short(&mut s);
    s.import(&[video("talk", 20.0)]).unwrap();
    s.open_timeline(None).unwrap();
    s.edit(&Edit::Split { at: 5.0, clips: vec![] }).unwrap();

    assert_eq!(s.undo().as_deref(), Some("Split"));
    assert_eq!((s.project().on, s.project().tracks[0].clips.len()), (None, 1));
    assert_eq!(s.undo().as_deref(), Some("Import"));
    assert_eq!((s.project().on, length(s.project())), (Some(short), 0.0));
    assert_eq!(s.undo().as_deref(), Some("New Short"));
    assert_eq!((s.project().on, s.project().shorts.len(), length(s.project())), (None, 0, 20.0));
    for _ in 0..3 {
        s.redo().unwrap();
    }
    assert_eq!((s.project().on, s.project().tracks[0].clips.len(), s.project().shorts.len()), (None, 2, 1));
}

#[test]
fn opening_a_timeline_is_no_edit_and_files_dont_keep_it() {
    let mut s = Session::default();
    s.import(&[video("talk", 20.0)]).unwrap();
    let short = add_short(&mut s);
    let dir = dir("open");
    s.save(Some(&dir)).unwrap();
    let undo = s.snapshot().undo.map(str::to_string);
    s.open_timeline(None).unwrap();
    assert!(!s.dirty());
    assert_eq!(s.snapshot().undo.map(str::to_string), undo);
    let version = s.version();
    s.open_timeline(Some(short)).unwrap();
    assert!(version != s.version(), "what was worked out for one timeline isn't for the other");
    assert!(s.open_timeline(Some(ShortId(1))).is_err());

    // Saved with the short open, it opens on the full video.
    s.save(None).unwrap();
    let opened = store::load(&dir).unwrap();
    assert_eq!((opened.on, length(&opened), opened.shorts.len(), opened.settings.width), (None, 20.0, 1, 1280));
    assert_eq!(opened, home(&s));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn projects_from_before_shorts_open_as_they_were() {
    let mut s = Session::default();
    s.import(&[video("talk", 20.0)]).unwrap();
    let dir = dir("old");
    s.save(Some(&dir)).unwrap();
    let file = dir.join(store::PROJECT_FILE);
    let mut old: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    old["version"] = 13.into();
    assert!(old.as_object_mut().unwrap().remove("shorts").is_some());
    assert!(old.get("on").is_none());
    std::fs::write(&file, serde_json::to_vec(&old).unwrap()).unwrap();
    assert_eq!(&store::load(&dir).unwrap(), s.project());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn shorts_are_named_renamed_and_deleted() {
    let mut s = Session::default();
    let (one, two) = (add_short(&mut s), add_short(&mut s));
    let names = |s: &Session| s.project().shorts.iter().map(|s| s.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&s), ["Short 1", "Short 2"]);
    s.edit(&Edit::RenameShort { short: one, name: " Hook ".into() }).unwrap();
    assert!(s.edit(&Edit::RenameShort { short: one, name: "  ".into() }).is_err());
    assert_eq!((names(&s), s.project().on), (vec!["Hook".to_string(), "Short 2".into()], Some(two)));
    // One that isn't open, then the open one.
    s.edit(&Edit::RemoveShort { short: one }).unwrap();
    assert_eq!((names(&s), s.project().on), (vec!["Short 2".to_string()], Some(two)));
    s.edit(&Edit::RemoveShort { short: two }).unwrap();
    assert_eq!((names(&s).len(), s.project().on), (0, None));
    assert!(s.edit(&Edit::RemoveShort { short: two }).is_err());
    s.undo().unwrap();
    assert_eq!((names(&s), s.project().on), (vec!["Short 2".to_string()], Some(two)));
    s.project().validate().unwrap();
}

#[test]
fn a_file_in_use_on_any_timeline_stays() {
    let mut s = Session::default();
    let short = add_short(&mut s);
    s.import(&[video("talk", 20.0)]).unwrap();
    let media = *s.project().media.keys().next().unwrap();
    s.open_timeline(None).unwrap();
    assert!(matches!(s.edit(&Edit::RemoveMedia { media: vec![media] }), Err(SessionError::Nothing(_))));
    // Nor is it read from one too short for that clip.
    assert!(s.relink(&[(media, video("other", 5.0))]).is_err());
    s.relink(&[(media, video("other", 30.0))]).unwrap();
    s.edit(&Edit::RemoveShort { short }).unwrap();
    s.edit(&Edit::RemoveMedia { media: vec![media] }).unwrap();
    assert!(s.project().media.is_empty());
}

#[test]
fn clips_are_pasted_from_one_timeline_to_another() {
    let mut s = Session::default();
    s.import(&[video("talk", 20.0)]).unwrap();
    let (track, clip) = (s.project().tracks[0].id, s.project().tracks[0].clips[0].clone());
    add_short(&mut s);
    s.edit(&Edit::Paste { clips: vec![Copied { track, kind: TrackKind::Video, clip }], at: 0.0, insert: false }).unwrap();
    assert_eq!((length(s.project()), s.project().tracks.len()), (20.0, 2));
    assert_eq!(length(&home(&s)), 20.0);
    s.project().validate().unwrap();
}

#[test]
fn a_changeset_stays_with_its_timeline() {
    let mut s = Session::default();
    s.import(&[video("talk", 20.0)]).unwrap();
    let media = *s.project().media.keys().next().unwrap();
    let short = add_short(&mut s);
    s.import(&[video("talk", 20.0)]).unwrap();

    // For the short, applied and looked at from the full video.
    let c = s.open_changeset("Tighten", "agent");
    s.open_timeline(None).unwrap();
    let keep = s.propose(c, "first", Intent::CutSource { media, ranges: vec![(1.0, 2.0)] }).unwrap();
    s.propose(c, "second", Intent::CutSource { media, ranges: vec![(4.0, 6.0)] }).unwrap();
    assert_eq!(s.changesets()[0].on, Some(short));
    // The full video changes meanwhile.
    s.edit(&Edit::Split { at: 5.0, clips: vec![] }).unwrap();
    assert_eq!((s.staged(c).unwrap().on, length(s.staged(c).unwrap())), (Some(short), 17.0));
    let shown = s.preview(c, Some(keep)).unwrap().project;
    assert_eq!((shown.on, length(&shown)), (Some(short), 19.0));

    s.apply_changeset(c, Some(&[keep])).unwrap();
    assert_eq!((s.project().on, length(s.project()), length(&home(&s))), (Some(short), 19.0, 20.0));
    s.open_timeline(None).unwrap();
    s.undo().unwrap();
    assert_eq!((s.project().on, length(s.project())), (Some(short), 20.0));

    // All of one is applied to its own timeline too.
    let c = s.open_changeset("Tighten", "agent");
    s.propose(c, "cut", Intent::CutSource { media, ranges: vec![(1.0, 2.0)] }).unwrap();
    s.open_timeline(None).unwrap();
    s.apply_changeset(c, None).unwrap();
    assert_eq!((length(s.project()), length(&home(&s))), (19.0, 20.0));

    // Without its short, none of it fits.
    let c = s.open_changeset("Tighten", "agent");
    s.propose(c, "cut", Intent::CutSource { media, ranges: vec![(8.0, 9.0)] }).unwrap();
    s.edit(&Edit::RemoveShort { short }).unwrap();
    assert!(s.changesets()[0].proposals[0].conflict.is_some());
    assert!(s.apply_changeset(c, None).is_err());
    assert_eq!(length(s.project()), 20.0);
    s.undo().unwrap();
    assert!(s.changesets()[0].proposals[0].conflict.is_none());
}

fn make(s: &mut Session, ranges: &[(f64, f64)]) -> ShortId {
    s.edit(&Edit::MakeShort { ranges: ranges.to_vec(), name: None }).unwrap();
    s.project().validate().unwrap();
    s.project().on.expect("a short that is made opens")
}

fn times(clips: &[Clip]) -> Vec<(f64, f64, f64)> {
    clips.iter().map(|c| (c.start.as_secs_f64(), c.source_in.as_secs_f64(), c.duration.as_secs_f64())).collect()
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

#[test]
fn a_short_is_made_from_parts_in_the_order_given() {
    let mut s = Session::default();
    s.import(&[video("talk", 20.0)]).unwrap();
    s.edit(&Edit::Split { at: 5.0, clips: vec![] }).unwrap();
    let clips: Vec<_> = s.project().tracks[0].clips.iter().map(|c| c.id).collect();
    s.edit(&Edit::SetLevel { clips: clips.clone(), gain: Some(-3.0), fade_in: Some(0.5), fade_out: Some(0.5), at: None }).unwrap();
    let full = s.project().clone();

    make(&mut s, &[(12.0, 14.0), (4.0, 5.0)]);
    let p = s.project();
    assert_eq!((p.settings.width, p.settings.height, length(p)), (1080, 1920, 3.0));
    let made = &p.tracks[0].clips;
    assert_eq!(times(made), [(0.0, 12.0, 2.0), (2.0, 4.0, 1.0)]);
    assert!(made.iter().all(|c| !clips.contains(&c.id) && c.level.gain == full.tracks[0].clips[0].level.gain));
    // A fade stays only where the clip still ends.
    let fades = |c: &Clip| (c.level.fade_in.as_secs_f64(), c.level.fade_out.as_secs_f64());
    assert_eq!((fades(&made[0]), fades(&made[1])), ((0.0, 0.0), (0.0, 0.5)));
    // The middle fills the frame.
    assert!(made.iter().all(|c| near(c.placement.scale, 256.0 / 81.0) && (c.placement.x, c.placement.y) == (0.0, 0.0) && !c.placement.backdrop));
    assert_eq!(home(&s).tracks, full.tracks);

    // Only the full video is made into shorts, and only where there is some.
    assert!(s.edit(&Edit::MakeShort { ranges: vec![(0.0, 1.0)], name: None }).is_err());
    assert_eq!(s.undo().as_deref(), Some("Make Short"));
    assert_eq!((s.project().on, s.project().shorts.len()), (None, 0));
    for nothing in [vec![], vec![(30.0, 40.0)], vec![(5.0, 5.0)], vec![(f64::NAN, 1.0)]] {
        assert!(s.edit(&Edit::MakeShort { ranges: nothing, name: None }).is_err());
    }
}

#[test]
fn a_short_keeps_overlays_and_words_but_not_scenes() {
    let mut s = Session::default();
    s.import(&[video("talk", 20.0)]).unwrap();
    s.import_on_top(&[video("logo", 20.0), video("cutaway", 20.0)], 0.0).unwrap();
    let find = |p: &Project, name: &str| p.tracks.iter().flat_map(|t| &t.clips).find(|c| p.media.get(&c.media).is_some_and(|m| m.path.ends_with(format!("{name}.mp4")))).cloned();
    let logo = find(s.project(), "logo").unwrap().id;
    let change = PlacementChange { x: Some(0.4), y: Some(-0.4), scale: Some(0.1), ..Default::default() };
    s.edit(&Edit::Place { clips: vec![logo], change, reset: false, at: None }).unwrap();
    let words = PlacementChange { x: Some(0.2), y: Some(0.3), ..Default::default() };
    s.edit(&Edit::AddTitle { at: 1.0, length: Some(2.0), style: TitleStyle::Card, title: Box::default(), change: words }).unwrap();
    let scene = serde_json::json!({ "name": "Chart", "layers": [{ "name": "box", "kind": "rectangle", "width": 100, "height": 100, "fill": "#ff0000" }] });
    s.edit(&Edit::AddScene { at: 1.0, length: 2.0, scene: serde_json::from_value(scene).unwrap(), cue: None }).unwrap();

    make(&mut s, &[(0.0, 4.0)]);
    let p = s.project();
    let logo = find(p, "logo").unwrap().placement;
    assert_eq!((logo.x, logo.y, logo.scale), (0.4, -0.4, 0.1));
    if let Some(cutaway) = find(p, "cutaway") {
        assert!(near(cutaway.placement.scale, 256.0 / 81.0));
    }
    let all: Vec<&Clip> = p.tracks.iter().flat_map(|t| &t.clips).collect();
    let title = all.iter().find(|c| c.title.is_some()).unwrap();
    assert_eq!((title.placement.x, title.placement.y), (0.0, 0.3));
    assert!(all.iter().all(|c| c.scene.is_none()));
    assert!(p.tracks.iter().filter(|t| t.clips.is_empty()).count() <= 1, "only the empty main sound track is kept");
}

#[test]
fn footage_is_framed_by_the_part_to_show() {
    let mut s = Session::default();
    s.import(&[video("talk", 20.0)]).unwrap();
    make(&mut s, &[(0.0, 4.0)]);
    let clip = s.project().tracks[0].clips[0].id;
    let mut frame = |framing| {
        s.edit(&Edit::Frame { clips: vec![clip], framing }).unwrap();
        s.project().clip(clip).unwrap().1.placement
    };
    let width = 256.0 / 81.0;
    let right = frame(Framing::Fill { x: 1.0, y: 0.5 });
    assert!(near(right.x, -(width - 1.0) / 2.0) && right.y == 0.0, "no further than its edge: {right:?}");
    let third = frame(Framing::Fill { x: 0.4, y: 0.0 });
    assert!(near(third.x, 0.1 * width) && third.y == 0.0);
    let whole = frame(Framing::Whole);
    assert_eq!((whole.x, whole.y, whole.scale, whole.backdrop), (0.0, 0.0, 1.0, true));
    // Moving it by hand keeps what is behind it.
    s.edit(&Edit::Place { clips: vec![clip], change: PlacementChange { scale: Some(0.8), ..Default::default() }, reset: false, at: None }).unwrap();
    assert!(s.project().clip(clip).unwrap().1.placement.backdrop);

    assert!(s.edit(&Edit::Frame { clips: vec![clip], framing: Framing::Fill { x: f64::NAN, y: 0.5 } }).is_err());
    assert!(s.edit(&Edit::Frame { clips: vec![], framing: Framing::Whole }).is_err());
    // As the UI writes it.
    let sent: Framing = serde_json::from_str(r#"{ "as": "fill", "x": 0.2 }"#).unwrap();
    assert_eq!(sent, Framing::Fill { x: 0.2, y: 0.5 });
}

/// A short of 10 seconds of talk, following a face that is at `face` of the
/// picture across, `t` seconds into the file.
fn following(face: impl Fn(f64) -> f64, cuts: Vec<f64>, before: impl Fn(&mut Session)) -> (Session, Clip) {
    let mut s = Session::default();
    s.import(&[video("talk", 20.0)]).unwrap();
    make(&mut s, &[(0.0, 10.0)]);
    before(&mut s);
    let clip = s.project().tracks[0].clips[0].id;
    let seen = (0..100).map(|i| f64::from(i) * 0.2).map(|t| (t, face(t), 0.4)).collect();
    s.edit(&Edit::Follow { faces: vec![FacePath { clip, seen, cuts }] }).unwrap();
    s.project().validate().unwrap();
    let clip = s.project().clip(clip).unwrap().1.clone();
    (s, clip)
}

/// The middle of what shows at `t` seconds, from 0 to 1 across the picture.
fn shows(c: &Clip, t: f64) -> f64 {
    0.5 - c.posed(Time::from_secs_f64(t)).placement.x / (256.0 / 81.0)
}

/// What of the picture's width the tall frame has.
const SHOWN: f64 = 81.0 / 256.0;

#[test]
fn a_face_that_stays_is_held_still() {
    // Nodding, breathing, and one look that found something else.
    let (_, c) = following(|t| if (t - 5.0).abs() < 0.01 { 0.8 } else { 0.4 + 0.02 * (t * 3.0).sin() }, vec![], |_| ());
    assert_eq!(c.keys.of(Prop::X).len(), 1);
    assert!((shows(&c, 0.0) - 0.4).abs() < 0.01);
    assert_eq!((c.placement.scale, c.placement.y), (256.0 / 81.0, 0.0));
}

#[test]
fn a_face_that_moves_stays_in_the_frame() {
    // Walks across for three seconds, with a step to and fro, and stays.
    let walk = |t: f64| 0.2 + 0.6 * ((t - 3.0) / 3.0).clamp(0.0, 1.0) + 0.01 * (t * 9.0).sin();
    let (_, c) = following(walk, vec![], |_| ());
    let mut before = shows(&c, 0.0);
    for k in 0..250 {
        let t = f64::from(k) / 25.0;
        let now = shows(&c, t);
        assert!((now - walk(t)).abs() < 0.4 * SHOWN, "at {t}: shows {now}, the face is at {}", walk(t));
        assert!(now >= before - 1e-9, "it only goes the way they do: {before} to {now} at {t}");
        assert!(now - before < 0.03, "no jump at {t}");
        before = now;
    }
    assert_eq!((shows(&c, 0.0), shows(&c, 2.0)), (shows(&c, 1.0), shows(&c, 1.0)), "still until they set off");
    assert_eq!(shows(&c, 7.0), shows(&c, 9.9), "and once they are there");
    assert!(c.keys.of(Prop::X).len() <= 4, "few enough to fix by hand: {:?}", c.keys);
}

#[test]
fn it_jumps_where_the_footage_cuts() {
    let sides = |t: f64| if t < 4.0 { 0.3 } else { 0.7 };
    let (_, c) = following(sides, vec![4.0], |_| ());
    assert!((shows(&c, 3.96) - 0.3).abs() < 1e-9 && (shows(&c, 4.0) - 0.7).abs() < 1e-9);

    // Twice as fast, the cut is at two seconds.
    let speed = |reverse| move |s: &mut Session| {
        let clips = vec![s.project().tracks[0].clips[0].id];
        s.edit(&Edit::SetSpeed { clips, speed: Some(2.0), reverse: Some(reverse), ripple: true }).unwrap();
    };
    let (_, c) = following(sides, vec![4.0], speed(false));
    assert!((shows(&c, 1.96) - 0.3).abs() < 1e-9 && (shows(&c, 2.0) - 0.7).abs() < 1e-9);
    // Backwards, the last frame before it is the one that ends there.
    let (_, c) = following(sides, vec![4.0], speed(true));
    assert!((shows(&c, 2.96) - 0.7).abs() < 1e-9 && (shows(&c, 3.0) - 0.3).abs() < 1e-9, "{} {}", shows(&c, 2.96), shows(&c, 3.0));
}

#[test]
fn following_is_an_edit_like_any_other() {
    let (mut s, c) = following(|t| if t < 5.0 { 0.0 } else { 1.0 }, vec![], |_| ());
    // No further than the picture's edge being the frame's.
    assert!((shows(&c, 0.0) - SHOWN / 2.0).abs() < 1e-9 && (shows(&c, 9.0) - 1.0 + SHOWN / 2.0).abs() < 1e-9);
    // Filling it another way ends it.
    s.edit(&Edit::Frame { clips: vec![c.id], framing: Framing::CENTRE }).unwrap();
    assert!(!s.project().clip(c.id).unwrap().1.keys.has(Prop::X));
    assert_eq!(s.undo().as_deref(), Some("Framing"));
    assert_eq!(s.undo().as_deref(), Some("Follow the Face"));

    let path = |seen| FacePath { clip: c.id, seen, cuts: vec![] };
    for faces in [vec![], vec![path(vec![])], vec![path(vec![(0.0, f64::NAN, 0.5)])], vec![path(vec![(15.0, 0.5, 0.5)])]] {
        assert!(s.edit(&Edit::Follow { faces }).is_err());
    }
    // In a frame of the footage's own shape there is nowhere to go.
    s.open_timeline(None).unwrap();
    let whole = s.project().tracks[0].clips[0].id;
    assert!(s.edit(&Edit::Follow { faces: vec![FacePath { clip: whole, seen: vec![(1.0, 0.2, 0.5)], cuts: vec![] }] }).is_err());
}

#[test]
fn shorts_export_to_files_named_after_them() {
    let mut s = Session::default();
    s.import(&[video("talk", 20.0)]).unwrap();
    for name in ["Why: a/b?", "why- a-b-", "..", "v1.5"] {
        s.open_timeline(None).unwrap();
        s.edit(&Edit::MakeShort { ranges: vec![(0.0, 2.0)], name: Some(name.into()) }).unwrap();
    }
    add_short(&mut s);
    let jobs = shorts(s.project(), std::path::Path::new("/out"), Format::H264);
    let names: Vec<_> = jobs.iter().map(|(_, path)| path.to_str().unwrap()).collect();
    assert_eq!(names, ["/out/Why- a-b-.mp4", "/out/why- a-b- 2.mp4", "/out/Short.mp4", "/out/v1.5.mp4"], "and none for the empty one");
    assert!(jobs.iter().all(|(p, _)| length(p) == 2.0 && p.settings.width == 1080));
}

/// Proposes a short of `parts`, media seconds, as a changeset of its own.
fn propose_short(s: &mut Session, name: &str, parts: &[(f64, f64)]) -> (u64, u64) {
    let media = *s.project().media.keys().next().unwrap();
    let c = s.open_changeset_on(None, name, "agent").unwrap();
    let parts = parts.iter().map(|&(from, to)| Part { media, from, to }).collect();
    let proposal = s.propose(c, "It stands alone", Intent::MakeShort { name: name.into(), parts }).unwrap();
    (c, proposal)
}

#[test]
fn shorts_are_proposed_and_kept_one_by_one() {
    let mut s = Session::default();
    s.import(&[video("talk", 20.0)]).unwrap();
    let media = *s.project().media.keys().next().unwrap();
    let (first, _) = propose_short(&mut s, "First", &[(12.0, 14.0), (4.0, 5.0)]);
    let (second, making) = propose_short(&mut s, "Second", &[(6.0, 9.0)]);
    let tighten = s.propose(second, "Tighten", Intent::CutSource { media, ranges: vec![(7.0, 8.0)] }).unwrap();
    assert_eq!((length(s.project()), s.project().shorts.len()), (20.0, 0), "nothing changes until it is kept");
    let made = |s: &Session, c: u64| s.changesets().iter().find(|x| x.id == c).unwrap().makes.clone().unwrap();
    let (a, b) = (made(&s, first), made(&s, second));
    assert_eq!((a.name.as_str(), a.length, b.name.as_str(), b.length), ("First", 3.0, "Second", 2.0));
    assert_eq!(times(&s.staged(first).unwrap().tracks[0].clips), [(0.0, 12.0, 2.0), (2.0, 4.0, 1.0)]);

    // The full video changes meanwhile: what is in each stays, less what was
    // cut from it, and it is still the same short.
    let c = s.open_changeset_on(None, "Cut", "agent").unwrap();
    s.propose(c, "cut", Intent::CutSource { media, ranges: vec![(0.0, 2.0), (12.4, 12.8)] }).unwrap();
    s.apply_changeset(c, None).unwrap();
    assert_eq!((made(&s, first).id, made(&s, first).length), (a.id, 2.6));
    assert_eq!(made(&s, second), b);

    // One is kept, and the other still waits.
    s.apply_changeset(first, None).unwrap();
    s.project().validate().unwrap();
    assert_eq!((s.project().on, length(s.project()), length(&home(&s))), (Some(a.id), 2.6, 17.6));
    assert_eq!(made(&s, second), b);

    // What follows is for the short, so without it there is nothing to apply.
    assert!(s.apply_changeset(second, Some(&[tighten])).is_err());
    assert_eq!(length(&home(&s)), 17.6);
    let alone = s.preview(second, Some(tighten)).unwrap();
    assert_eq!((alone.project.on, alone.with_earlier), (Some(b.id), true));
    s.apply_changeset(second, Some(&[making])).unwrap();
    assert_eq!((s.project().on, length(s.project()), s.project().shorts.len()), (Some(b.id), 3.0, 2));
}

#[test]
fn a_proposed_short_whose_part_is_cut_no_longer_fits() {
    let mut s = Session::default();
    s.import(&[video("talk", 20.0)]).unwrap();
    let media = *s.project().media.keys().next().unwrap();
    let (short, _) = propose_short(&mut s, "Gone", &[(6.0, 9.0)]);
    s.propose(short, "Tighten", Intent::CutSource { media, ranges: vec![(7.0, 8.0)] }).unwrap();
    let c = s.open_changeset_on(None, "Cut", "agent").unwrap();
    s.propose(c, "cut", Intent::CutSource { media, ranges: vec![(5.0, 10.0)] }).unwrap();
    s.apply_changeset(c, None).unwrap();
    let left = &s.changesets()[0];
    assert!(left.proposals.iter().all(|p| p.conflict.is_some()), "{:?}", left.proposals);
    assert_eq!(left.makes.as_ref().unwrap().name, "Gone");
    assert!(s.apply_changeset(short, None).is_err());
    s.undo().unwrap();
    assert!(s.changesets()[0].proposals.iter().all(|p| p.conflict.is_none()));
}

#[test]
fn a_proposed_short_takes_the_cut_rather_than_the_recording() {
    let mut s = Session::default();
    s.import(&[video("talk", 20.0)]).unwrap();
    // The whole recording, and after it a cut of the same.
    let media = *s.project().media.keys().next().unwrap();
    let c = s.open_changeset_on(None, "Cut", "agent").unwrap();
    s.propose(c, "again", Intent::Place { media, ranges: vec![(3.0, 5.0), (7.0, 9.0)], marks: vec![] }).unwrap();
    s.apply_changeset(c, None).unwrap();
    let (short, _) = propose_short(&mut s, "Once", &[(4.0, 8.0)]);
    let clips = &s.staged(short).unwrap().tracks[0].clips;
    let said: f64 = clips.iter().map(|c| c.duration.as_secs_f64()).sum();
    assert_eq!(said, 2.0, "{:?}", times(clips));
}
