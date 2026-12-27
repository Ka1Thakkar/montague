//! Headless tests of a project's several timelines: the full video's and its
//! shorts', which are edited apart and share the media.

use std::path::PathBuf;

use montague_lib::project::changeset::Intent;
use montague_lib::project::session::{Copied, Edit, Probe, Session, SessionError};
use montague_lib::project::{Project, Rate, ShortId, Time, TrackKind, store};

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
