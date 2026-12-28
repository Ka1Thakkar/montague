//! Headless tests of the editing session behind the timeline UI: import,
//! split, delete, ripple delete, detach sound, trim, move, undo and redo, and whether
//! the project counts as changed since it was saved.

use std::path::{Path, PathBuf};

use montague_lib::project::edit::Edge;
use montague_lib::project::session::{Copied, CropChange, Edit, NewTransition, PlacementChange, Probe, Session, SessionError, project_dir};
use montague_lib::project::{Clip, ClipId, EditError, MediaId, Op, Placement, Project, Rate, Speed, Time, Title, TitleChange, TitleStyle, TrackId, TrackKind, TransitionKind};

fn video(name: &str, secs: f64) -> Probe {
    Probe {
        path: PathBuf::from(format!("/media/{name}.mp4")),
        duration: Time::from_secs_f64(secs),
        has_video: true,
        has_audio: true,
        width: 1280,
        height: 720,
        fps: 25.0,
        still: false,
        aspect: 1280.0 / 720.0,
    }
}

fn music(name: &str, secs: f64) -> Probe {
    Probe {
        path: PathBuf::from(format!("/media/{name}.mp3")),
        duration: Time::from_secs_f64(secs),
        has_video: false,
        has_audio: true,
        width: 0,
        height: 0,
        fps: 0.0,
        still: false,
        aspect: 0.0,
    }
}

fn track(p: &Project, kind: TrackKind, n: usize) -> &montague_lib::project::Track {
    p.tracks.iter().filter(|t| t.kind == kind).nth(n).expect("track exists")
}

fn clip_ids(p: &Project, kind: TrackKind) -> Vec<ClipId> {
    track(p, kind, 0).clips.iter().map(|c| c.id).collect()
}

fn secs(s: f64) -> Time {
    Time::from_secs_f64(s)
}

#[test]
fn import_places_picture_and_sound_and_sets_the_format() {
    let mut s = Session::default();
    s.import(&[video("a", 4.0), music("song", 10.0), video("b", 2.0)]).unwrap();
    let p = s.project();
    p.validate().unwrap();
    assert_eq!(p.settings.rate, Rate { num: 25, den: 1 });
    assert_eq!((p.settings.width, p.settings.height), (1280, 720));
    let v = track(p, TrackKind::Video, 0);
    assert_eq!(v.clips.len(), 2);
    assert_eq!(v.clips[1].start, secs(4.0));
    let a = track(p, TrackKind::Audio, 0);
    assert_eq!(a.clips.len(), 1);
    assert_eq!(a.clips[0].duration, secs(10.0));

    // A second import of the same file reuses its media entry and doesn't
    // touch the settings again.
    s.import(&[Probe { fps: 60.0, ..video("a", 4.0) }]).unwrap();
    let p = s.project();
    assert_eq!(p.media.len(), 3);
    assert_eq!(p.settings.rate, Rate { num: 25, den: 1 });
    assert_eq!(track(p, TrackKind::Video, 0).clips.len(), 3);
    assert_eq!(s.undo().as_deref(), Some("Import"));
    assert_eq!(s.project().media.len(), 3);
}

#[test]
fn split_without_a_selection_cuts_every_track_at_the_frame() {
    let mut s = Session::default();
    s.import(&[video("a", 4.0), music("song", 10.0)]).unwrap();
    let before = s.project().clone();
    // 1.01 s snaps to frame 25 at 25 fps: 1.0 s.
    s.edit(&Edit::Split { at: 1.01, clips: vec![] }).unwrap();
    let p = s.project();
    p.validate().unwrap();
    for kind in [TrackKind::Video, TrackKind::Audio] {
        let clips = &track(p, kind, 0).clips;
        assert_eq!(clips.len(), 2, "{kind:?}");
        assert_eq!(clips[1].start, secs(1.0));
        assert_eq!(clips[1].source_in, secs(1.0));
    }
    assert_eq!(s.snapshot().undo, Some("Split"));
    s.undo();
    assert_eq!(s.project(), &before);
}

#[test]
fn split_with_a_selection_only_cuts_the_selection() {
    let mut s = Session::default();
    s.import(&[video("a", 4.0), music("song", 10.0)]).unwrap();
    let selected = clip_ids(s.project(), TrackKind::Audio);
    s.edit(&Edit::Split { at: 2.0, clips: selected }).unwrap();
    assert_eq!(track(s.project(), TrackKind::Video, 0).clips.len(), 1);
    assert_eq!(track(s.project(), TrackKind::Audio, 0).clips.len(), 2);
}

#[test]
fn split_at_an_edge_or_in_a_gap_does_nothing() {
    let mut s = Session::default();
    s.import(&[video("a", 4.0)]).unwrap();
    for at in [0.0, 4.0, 6.0] {
        let err = s.edit(&Edit::Split { at, clips: vec![] }).unwrap_err();
        assert!(matches!(err, SessionError::Nothing(_)), "at {at}: {err}");
    }
    assert_eq!(s.snapshot().undo, Some("Import"));
}

#[test]
fn delete_leaves_a_gap_and_ripple_delete_closes_it_on_every_track() {
    let mut s = Session::default();
    s.import(&[video("a", 6.0), music("song", 10.0)]).unwrap();
    s.edit(&Edit::Split { at: 2.0, clips: vec![] }).unwrap();
    s.edit(&Edit::Split { at: 3.0, clips: vec![] }).unwrap();
    let middle = clip_ids(s.project(), TrackKind::Video)[1];

    s.edit(&Edit::Delete { clips: vec![middle], ripple: false }).unwrap();
    let p = s.project();
    assert_eq!(track(p, TrackKind::Video, 0).clips.len(), 2);
    assert_eq!(track(p, TrackKind::Video, 0).clips[1].start, secs(3.0));
    assert_eq!(p.duration(), secs(10.0));
    s.undo();

    s.edit(&Edit::Delete { clips: vec![middle], ripple: true }).unwrap();
    let p = s.project();
    p.validate().unwrap();
    let v = &track(p, TrackKind::Video, 0).clips;
    assert_eq!(v.len(), 2);
    assert_eq!((v[1].start, v[1].source_in), (secs(2.0), secs(3.0)));
    // The music lost the same second, so it stays in sync with the picture.
    let a = &track(p, TrackKind::Audio, 0).clips;
    assert_eq!(a.iter().map(|c| c.duration).fold(Time::ZERO, |x, y| x + y), secs(9.0));
    assert_eq!(p.duration(), secs(9.0));
}

#[test]
fn ripple_deleting_several_clips_removes_each_range_once() {
    let mut s = Session::default();
    s.import(&[video("a", 6.0)]).unwrap();
    for at in [1.0, 2.0, 3.0, 4.0] {
        s.edit(&Edit::Split { at, clips: vec![] }).unwrap();
    }
    let ids = clip_ids(s.project(), TrackKind::Video);
    // [0,1) [1,2) [2,3) [3,4) [4,6): drop the second and the fourth.
    s.edit(&Edit::Delete { clips: vec![ids[3], ids[1]], ripple: true }).unwrap();
    let v = &track(s.project(), TrackKind::Video, 0).clips;
    let got: Vec<(Time, Time, Time)> = v.iter().map(|c| (c.start, c.source_in, c.duration)).collect();
    assert_eq!(
        got,
        vec![(secs(0.0), secs(0.0), secs(1.0)), (secs(1.0), secs(2.0), secs(1.0)), (secs(2.0), secs(4.0), secs(2.0))]
    );
}

#[test]
fn detach_sound_finds_a_free_audio_track_or_adds_one() {
    let mut s = Session::default();
    s.import(&[video("a", 4.0)]).unwrap();
    let clip = clip_ids(s.project(), TrackKind::Video)[0];
    s.edit(&Edit::DetachSound { clips: vec![clip] }).unwrap();
    let p = s.project();
    assert!(!track(p, TrackKind::Video, 0).clips[0].sound);
    assert_eq!(track(p, TrackKind::Audio, 0).clips.len(), 1);
    assert!(matches!(s.edit(&Edit::DetachSound { clips: vec![clip] }), Err(SessionError::Nothing(_))));
    s.undo();

    // With music in the way, the sound goes on a new track.
    s.import(&[music("song", 10.0)]).unwrap();
    s.edit(&Edit::DetachSound { clips: vec![clip] }).unwrap();
    let p = s.project();
    p.validate().unwrap();
    let a2 = track(p, TrackKind::Audio, 1);
    assert_eq!(a2.name, "A2");
    assert_eq!(a2.clips.len(), 1);
    s.undo();
    assert_eq!(s.project().tracks.iter().filter(|t| t.kind == TrackKind::Audio).count(), 1);
}

#[test]
fn dirty_follows_the_saved_state_through_undo_and_redo() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("montague-session-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut s = Session::default();
    assert!(!s.dirty());
    s.import(&[video("a", 4.0)]).unwrap();
    assert!(s.dirty());

    let saved = s.save(Some(&dir.join("Cut"))).unwrap();
    assert_eq!(saved, dir.join("Cut.montague"));
    assert!(!s.dirty());
    s.edit(&Edit::Split { at: 1.0, clips: vec![] }).unwrap();
    assert!(s.dirty());
    s.undo();
    assert!(!s.dirty(), "back at the saved state");
    s.undo();
    assert!(s.dirty());
    s.redo();
    assert!(!s.dirty());
    s.redo();
    assert!(s.dirty());
    // A different edit from the saved state is a change, even at the same
    // depth of history.
    s.undo();
    s.edit(&Edit::Split { at: 2.0, clips: vec![] }).unwrap();
    assert!(s.dirty());

    // Saving again goes where it went before; opening finds it by folder or
    // by its project file.
    s.save(None).unwrap();
    for path in [saved.clone(), saved.join("project.json")] {
        let opened = Session::open(&path).unwrap();
        assert_eq!(opened.project(), s.project());
        assert_eq!(opened.path(), Some(saved.as_path()));
        assert!(!opened.dirty());
    }
    assert!(matches!(Session::default().save(None), Err(SessionError::Nothing(_))));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn project_folders_always_end_in_montague() {
    assert_eq!(project_dir("/a/Cut".as_ref()), PathBuf::from("/a/Cut.montague"));
    assert_eq!(project_dir("/a/Cut.montague".as_ref()), PathBuf::from("/a/Cut.montague"));
    assert_eq!(project_dir("/a/v1.2".as_ref()), PathBuf::from("/a/v1.2.montague"));
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// Random edits, undos and redos: every state is valid, the timeline length
/// only changes by what ripple delete and import say, and undoing everything
/// gets back to the blank project.
#[test]
fn random_edits_stay_valid_and_undo_completely() {
    let mut useful = 0;
    for seed in 1..=40u64 {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let mut s = Session::default();
        let blank = s.project().clone();
        let mut states = vec![blank.clone()];
        for _ in 0..30 {
            let p = s.project().clone();
            let all: Vec<ClipId> = p.tracks.iter().flat_map(|t| t.clips.iter().map(|c| c.id)).collect();
            let pick = |rng: &mut Rng| -> Vec<ClipId> {
                if all.is_empty() { vec![] } else { (0..1 + rng.below(2)).map(|_| all[rng.below(all.len())]).collect() }
            };
            let tracks: Vec<_> = p.tracks.iter().map(|t| t.id).collect();
            let result = match rng.below(10) {
                0 => s.import(&[if rng.below(2) == 0 { video("a", 3.0) } else { music("m", 5.0) }]),
                1 | 2 => s.edit(&Edit::Split { at: rng.below(300) as f64 / 25.0, clips: vec![] }),
                3 => s.edit(&Edit::Split { at: rng.below(300) as f64 / 25.0, clips: pick(&mut rng) }),
                4 => s.edit(&Edit::Delete { clips: pick(&mut rng), ripple: false }),
                5 => {
                    let clips = pick(&mut rng);
                    // The union of the deleted clips' ranges comes out of
                    // every track: each surviving clip's end moves up by the
                    // part of it before that end.
                    let mut cut: Vec<(Time, Time)> =
                        clips.iter().filter_map(|&id| p.clip(id)).map(|(_, c)| (c.start, c.end())).collect();
                    cut.sort();
                    let before = |t: Time| {
                        let mut total = Time::ZERO;
                        let mut reach = Time::ZERO;
                        for &(a, b) in &cut {
                            let (a, b) = (a.max(reach), b.min(t));
                            if b > a {
                                total += b - a;
                            }
                            reach = reach.max(b);
                        }
                        total
                    };
                    let expected = p
                        .tracks
                        .iter()
                        .flat_map(|t| &t.clips)
                        .filter(|c| before(c.end()) - before(c.start) < c.duration)
                        .map(|c| c.end() - before(c.end()))
                        .max()
                        .unwrap_or(Time::ZERO);
                    let out = s.edit(&Edit::Delete { clips, ripple: true });
                    if out.is_ok() {
                        assert_eq!(s.project().duration(), expected, "seed {seed}");
                    }
                    out
                }
                6 => s.edit(&Edit::DetachSound { clips: pick(&mut rng) }),
                7 => match pick(&mut rng).first() {
                    Some(&clip) => s.edit(&Edit::Trim {
                        clip,
                        edge: if rng.below(2) == 0 { Edge::Start } else { Edge::End },
                        to: rng.below(300) as f64 / 25.0,
                    }),
                    None => Ok(()),
                },
                8 => {
                    let track = (rng.below(3) == 0 && !tracks.is_empty()).then(|| tracks[rng.below(tracks.len())]);
                    let out = s.edit(&Edit::Move {
                        clips: pick(&mut rng),
                        by: (rng.below(200) as f64 - 100.0) / 25.0,
                        track,
                    });
                    // A clip that has nothing to play on the chosen track is
                    // refused as a whole.
                    match out {
                        Err(SessionError::Edit(EditError::WrongTrackKind { .. })) => {
                            assert_eq!(s.project(), &p, "seed {seed}");
                            Ok(())
                        }
                        out => out,
                    }
                }
                _ => {
                    if rng.below(2) == 0 {
                        if s.undo().is_some() {
                            states.pop();
                        }
                    } else if s.redo().is_some() {
                        states.push(s.project().clone());
                    }
                    Ok(())
                }
            };
            match result {
                Ok(()) if s.project() != states.last().unwrap() => {
                    states.push(s.project().clone());
                    useful += 1;
                }
                Ok(()) => {}
                Err(SessionError::Nothing(_)) => assert_eq!(s.project(), &p, "seed {seed}"),
                Err(e) => panic!("seed {seed}: {e}"),
            }
            s.project().validate().unwrap_or_else(|e| panic!("seed {seed}: {e}"));
            assert_eq!(s.project(), states.last().unwrap(), "seed {seed}");
        }
        while s.undo().is_some() {}
        assert_eq!(s.project(), &blank, "seed {seed}");
    }
    assert!(useful > 250, "only {useful} edits changed anything");
}

#[test]
fn a_save_only_marks_the_state_it_wrote_as_saved() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("montague-save-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut s = Session::default();
    s.import(&[video("a", 4.0)]).unwrap();

    // An edit lands while the save is being written.
    let save = s.prepare_save(Some(&dir.join("Cut"))).unwrap();
    s.edit(&Edit::Split { at: 1.0, clips: vec![] }).unwrap();
    save.write().unwrap();
    s.finish_save(&save);
    assert!(s.dirty(), "the split isn't on disk");
    assert_eq!(s.path(), Some(save.dir.as_path()));
    s.undo();
    assert!(!s.dirty(), "the state on disk");

    // A save that finishes after another project was opened leaves the new
    // one alone.
    let save = s.prepare_save(None).unwrap();
    let mut other = Session::default();
    other.import(&[video("b", 2.0)]).unwrap();
    assert_ne!(other.id(), s.id());
    save.write().unwrap();
    other.finish_save(&save);
    assert!(other.dirty());
    assert_eq!(other.path(), None);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn trim_stops_at_the_media_and_the_neighbours() {
    let mut s = Session::default();
    s.import(&[video("a", 4.0), video("b", 2.0)]).unwrap();
    let [a, b] = clip_ids(s.project(), TrackKind::Video)[..] else { panic!("two clips") };
    let get = |s: &Session, id| s.project().clip(id).unwrap().1.clone();

    // The end in to 3 s, then out as far as it goes: the media ends at 4 s,
    // where b also starts.
    s.edit(&Edit::Trim { clip: a, edge: Edge::End, to: 3.0 }).unwrap();
    assert_eq!(get(&s, a).duration, secs(3.0));
    s.edit(&Edit::Trim { clip: a, edge: Edge::End, to: 10.0 }).unwrap();
    assert_eq!(get(&s, a).end(), secs(4.0));

    // b's start in by a second hides its first second of media; out again
    // it can't go past the media's start, even with room before it.
    s.edit(&Edit::Trim { clip: a, edge: Edge::End, to: 2.0 }).unwrap();
    s.edit(&Edit::Trim { clip: b, edge: Edge::Start, to: 5.0 }).unwrap();
    let c = get(&s, b);
    assert_eq!((c.start, c.source_in, c.duration), (secs(5.0), secs(1.0), secs(1.0)));
    s.edit(&Edit::Trim { clip: b, edge: Edge::Start, to: 0.0 }).unwrap();
    let c = get(&s, b);
    assert_eq!((c.start, c.source_in, c.duration), (secs(4.0), Time::ZERO, secs(2.0)));
    let err = s.edit(&Edit::Trim { clip: b, edge: Edge::Start, to: 3.0 }).unwrap_err();
    assert!(matches!(err, SessionError::Nothing(_)), "{err}");

    // Never shorter than a frame (25 fps).
    s.edit(&Edit::Trim { clip: b, edge: Edge::Start, to: 9.0 }).unwrap();
    assert_eq!(get(&s, b).duration, secs(0.04));
    s.project().validate().unwrap();
    assert_eq!(s.snapshot().undo, Some("Trim"));
}

#[test]
fn move_keeps_spacing_and_stops_against_other_clips() {
    let mut s = Session::default();
    s.import(&[video("a", 6.0)]).unwrap();
    s.edit(&Edit::Split { at: 2.0, clips: vec![] }).unwrap();
    s.edit(&Edit::Split { at: 4.0, clips: vec![] }).unwrap();
    let ids = clip_ids(s.project(), TrackKind::Video);
    let starts = |s: &Session| track(s.project(), TrackKind::Video, 0).clips.iter().map(|c| c.start).collect::<Vec<_>>();

    // The first and last clips move together and keep 4 s between them;
    // 10.01 s snaps to a frame.
    s.edit(&Edit::Move { clips: vec![ids[0], ids[2]], by: 10.01, track: None }).unwrap();
    assert_eq!(starts(&s), vec![secs(2.0), secs(10.0), secs(14.0)]);
    s.undo();

    // The last clip moved away, then dragged back into the middle one:
    // it stops at the middle clip's end, and can't go further.
    s.edit(&Edit::Move { clips: vec![ids[2]], by: 3.0, track: None }).unwrap();
    s.edit(&Edit::Move { clips: vec![ids[2]], by: -4.5, track: None }).unwrap();
    assert_eq!(starts(&s), vec![Time::ZERO, secs(2.0), secs(4.0)]);
    let err = s.edit(&Edit::Move { clips: vec![ids[2]], by: -1.5, track: None }).unwrap_err();
    assert!(matches!(err, SessionError::Nothing(_)), "{err}");

    // Into free space it goes exactly where asked.
    s.edit(&Edit::Move { clips: vec![ids[1]], by: 5.0, track: None }).unwrap();
    assert_eq!(starts(&s), vec![Time::ZERO, secs(4.0), secs(7.0)]);
    s.project().validate().unwrap();
}

#[test]
fn moving_to_another_track_finds_room_and_checks_the_kind() {
    let mut s = Session::default();
    s.import(&[video("a", 4.0), music("song", 3.0)]).unwrap();
    let v = clip_ids(s.project(), TrackKind::Video)[0];
    // A1 holds the song, so the picture's sound goes to a new A2.
    s.edit(&Edit::DetachSound { clips: vec![v] }).unwrap();
    let a1 = track(s.project(), TrackKind::Audio, 0).id;
    let sound = track(s.project(), TrackKind::Audio, 1).clips[0].id;

    // Onto A1 at the same time it would overlap the song, so it lands
    // right after it.
    s.edit(&Edit::Move { clips: vec![sound], by: 0.0, track: Some(a1) }).unwrap();
    let a = &track(s.project(), TrackKind::Audio, 0).clips;
    assert_eq!(a.len(), 2);
    assert_eq!(a[1].start, secs(3.0));
    assert!(track(s.project(), TrackKind::Audio, 1).clips.is_empty());

    // Picture can't go on an audio track; nothing changes.
    let before = s.project().clone();
    let err = s.edit(&Edit::Move { clips: vec![v], by: 0.0, track: Some(a1) }).unwrap_err();
    assert!(matches!(err, SessionError::Edit(EditError::WrongTrackKind { .. })), "{err}");
    assert_eq!(s.project(), &before);
}

fn media_id(p: &Project, name: &str) -> montague_lib::project::MediaId {
    p.media.values().find(|m| m.path.to_string_lossy().contains(name)).expect("media").id
}

#[test]
fn a_changeset_waits_for_the_user_and_applies_as_one_step() {
    use montague_lib::project::changeset::Intent;
    let mut s = Session::default();
    s.import(&[video("talk", 10.0), music("song", 20.0)]).unwrap();
    let before = s.project().clone();
    let talk = media_id(&before, "talk");

    let c = s.open_changeset("Cut the silences", "claude");
    s.propose(c, "Cut 2–3 s", Intent::CutSource { media: talk, ranges: vec![(2.0, 3.0)] }).unwrap();
    // The second proposal is in media time, so it needn't know the first
    // already moved things up.
    s.propose(c, "Cut 6–8 s", Intent::CutSource { media: talk, ranges: vec![(6.0, 8.0)] }).unwrap();
    assert_eq!(s.project(), &before, "nothing changes until the user applies it");
    assert_eq!(s.changesets()[0].proposals.len(), 2);
    let staged = s.staged(c).unwrap().clone();
    assert_eq!(track(&staged, TrackKind::Video, 0).clips.iter().map(|c| c.duration.0).sum::<i64>(), secs(7.0).0);
    // Every track loses the same time, so the music stays in sync.
    assert_eq!(track(&staged, TrackKind::Audio, 0).clips.iter().map(|c| c.duration.0).sum::<i64>(), secs(17.0).0);

    // Proposing something that doesn't fit is refused.
    let nowhere = s.propose(c, "Cut 30 s", Intent::CutSource { media: talk, ranges: vec![(30.0, 31.0)] });
    assert!(matches!(nowhere, Err(SessionError::Nothing(_))), "{nowhere:?}");

    s.apply_changeset(c, None).unwrap();
    assert_eq!(s.project(), &staged);
    assert!(s.changesets().is_empty());
    assert_eq!(s.undo().as_deref(), Some("Cut the silences"));
    assert_eq!(s.project(), &before);
}

#[test]
fn a_media_cut_follows_the_sound_when_it_is_slipped() {
    use montague_lib::project::changeset::Intent;
    let mut s = Session::default();
    s.import(&[video("talk", 10.0)]).unwrap();
    let talk = media_id(s.project(), "talk");
    let picture = clip_ids(s.project(), TrackKind::Video)[0];
    s.edit(&Edit::DetachSound { clips: vec![picture] }).unwrap();
    // The sound now plays a second after the picture.
    let sound = clip_ids(s.project(), TrackKind::Audio)[0];
    s.edit(&Edit::Move { clips: vec![sound], by: 1.0, track: None }).unwrap();

    let c = s.open_changeset("Cut a pause", "claude");
    s.propose(c, "Cut 2–3 s", Intent::CutSource { media: talk, ranges: vec![(2.0, 3.0)] }).unwrap();
    s.apply_changeset(c, None).unwrap();
    // Taken out once, where it is heard (3–4 s on the timeline), not also
    // where the picture shows it.
    let sound = &track(s.project(), TrackKind::Audio, 0).clips;
    let heard: Vec<(f64, f64)> =
        sound.iter().map(|c| (c.source_in.as_secs_f64(), (c.source_in + c.duration).as_secs_f64())).collect();
    assert_eq!(heard, vec![(0.0, 2.0), (3.0, 10.0)]);
    let picture: i64 = track(s.project(), TrackKind::Video, 0).clips.iter().map(|c| c.duration.0).sum();
    assert_eq!(picture, secs(9.0).0);
}

#[test]
fn applying_part_of_a_changeset_cuts_the_right_media_time() {
    use montague_lib::project::changeset::Intent;
    let mut s = Session::default();
    s.import(&[video("talk", 10.0)]).unwrap();
    let talk = media_id(s.project(), "talk");
    let c = s.open_changeset("Tighten", "claude");
    s.propose(c, "Cut 2–3 s", Intent::CutSource { media: talk, ranges: vec![(2.0, 3.0)] }).unwrap();
    let second = s.propose(c, "Cut 6–8 s", Intent::CutSource { media: talk, ranges: vec![(6.0, 8.0)] }).unwrap();

    // The user trims the first second off meanwhile, then applies only the
    // second proposal: 6–8 s of the media goes, wherever it now sits.
    let first = clip_ids(s.project(), TrackKind::Video)[0];
    s.edit(&Edit::Trim { clip: first, edge: Edge::Start, to: 1.0 }).unwrap();
    s.apply_changeset(c, Some(&[second])).unwrap();
    let clips = &track(s.project(), TrackKind::Video, 0).clips;
    let shown: Vec<(f64, f64)> =
        clips.iter().map(|c| (c.source_in.as_secs_f64(), (c.source_in + c.duration).as_secs_f64())).collect();
    assert_eq!(shown, vec![(1.0, 6.0), (8.0, 10.0)]);
    assert_eq!(clips[0].start, secs(1.0));
    assert_eq!(clips[1].start, clips[0].end());
}

#[test]
fn a_proposal_that_no_longer_fits_blocks_the_whole_changeset() {
    use montague_lib::project::changeset::Intent;
    let mut s = Session::default();
    s.import(&[video("a", 4.0), video("b", 4.0)]).unwrap();
    let [a, b] = clip_ids(s.project(), TrackKind::Video)[..] else { panic!() };
    let c = s.open_changeset("Rearrange", "claude");
    s.propose(c, "Delete a", Intent::Edit { edit: Edit::Delete { clips: vec![a], ripple: false } }).unwrap();
    s.propose(c, "Trim b", Intent::Edit { edit: Edit::Trim { clip: b, edge: Edge::End, to: 7.0 } }).unwrap();
    let before = s.project().clone();

    // The user deletes b; trimming it can't happen any more.
    s.edit(&Edit::Delete { clips: vec![b], ripple: false }).unwrap();
    let after_delete = s.project().clone();
    let shown = &s.changesets()[0].proposals;
    assert_eq!((shown[0].conflict.is_some(), shown[1].conflict.is_some()), (false, true), "the UI can show which");
    let result = s.apply_changeset(c, None);
    assert!(matches!(&result, Err(SessionError::Conflict { label, .. }) if label == "Trim b"), "{result:?}");
    assert_eq!(s.project(), &after_delete, "nothing applied");
    assert_eq!(s.changesets().len(), 1, "still open");

    // Undoing the delete makes it fit again.
    s.undo();
    assert!(s.changesets()[0].proposals.iter().all(|p| p.conflict.is_none()));
    s.redo();
    s.reject_changeset(c).unwrap();
    assert!(s.changesets().is_empty());
    s.undo();
    assert_eq!(s.project(), &before);
    assert!(matches!(s.apply_changeset(c, None), Err(SessionError::UnknownChangeset(_))));
}

#[test]
fn a_proposal_can_name_a_clip_an_earlier_one_made() {
    use montague_lib::project::changeset::Intent;
    let mut s = Session::default();
    s.import(&[video("talk", 10.0)]).unwrap();
    let talk = media_id(s.project(), "talk");
    let c = s.open_changeset("Tighten", "claude");
    s.propose(c, "Cut 4–5 s", Intent::CutSource { media: talk, ranges: vec![(4.0, 5.0)] }).unwrap();
    // The cut made a new clip for the part after it; delete that.
    let tail = track(s.staged(c).unwrap(), TrackKind::Video, 0).clips[1].id;
    s.propose(c, "Drop the rest", Intent::Edit { edit: Edit::Delete { clips: vec![tail], ripple: false } }).unwrap();
    let staged = s.staged(c).unwrap().clone();
    assert_eq!(track(&staged, TrackKind::Video, 0).clips.len(), 1);
    s.apply_changeset(c, None).unwrap();
    assert_eq!(s.project(), &staged);
}

/// The same, when the proposals are worked out again: some left out, or the
/// user edited first. The later proposal still finds the clip it names.
#[test]
fn a_dependent_proposal_survives_partial_apply_and_user_edits() {
    use montague_lib::project::changeset::Intent;
    for edit_first in [false, true] {
        let mut s = Session::default();
        s.import(&[video("talk", 10.0), music("song", 20.0)]).unwrap();
        let talk = media_id(s.project(), "talk");
        let c = s.open_changeset("Tighten", "claude");
        let cut = s.propose(c, "Cut 4–5 s", Intent::CutSource { media: talk, ranges: vec![(4.0, 5.0)] }).unwrap();
        let tail = track(s.staged(c).unwrap(), TrackKind::Video, 0).clips[1].id;
        let drop = s.propose(c, "Drop the rest", Intent::Edit { edit: Edit::Delete { clips: vec![tail], ripple: false } }).unwrap();
        let song = clip_ids(s.project(), TrackKind::Audio)[0];
        let other = s.propose(c, "Split the music", Intent::Edit { edit: Edit::Split { at: 2.0, clips: vec![song] } }).unwrap();
        if edit_first {
            // Unrelated: split the music after everything else.
            s.edit(&Edit::Split { at: 18.0, clips: vec![] }).unwrap();
            assert!(s.changesets()[0].proposals.iter().all(|p| p.conflict.is_none()), "{:?}", s.changesets()[0].proposals);
        }
        s.apply_changeset(c, Some(&[cut, drop])).unwrap();
        let v = &track(s.project(), TrackKind::Video, 0).clips;
        assert_eq!(v.len(), 1, "the tail was dropped (edit first: {edit_first})");
        assert_eq!(v[0].duration, secs(4.0));
        let _ = other;
    }
}

/// A proposal naming a clip the user has since deleted is shown as a
/// conflict rather than quietly doing nothing.
#[test]
fn a_proposal_whose_clip_is_gone_is_a_conflict() {
    use montague_lib::project::changeset::Intent;
    let mut s = Session::default();
    s.import(&[video("talk", 10.0)]).unwrap();
    let clip = clip_ids(s.project(), TrackKind::Video)[0];
    let c = s.open_changeset("Tidy", "claude");
    s.propose(c, "Split", Intent::Edit { edit: Edit::Split { at: 2.0, clips: vec![clip] } }).unwrap();
    s.edit(&Edit::Delete { clips: vec![clip], ripple: false }).unwrap();
    assert!(s.changesets()[0].proposals[0].conflict.is_some());
    assert!(s.apply_changeset(c, None).is_err());
}

#[test]
fn placed_takes_follow_one_another_in_order_and_carry_on_without_a_cut() {
    use montague_lib::project::changeset::Intent;
    let mut s = Session::default();
    s.import(&[video("talk", 30.0), music("voice", 20.0)]).unwrap();
    let talk = media_id(s.project(), "talk");
    let voice = media_id(s.project(), "voice");
    // Start from an empty timeline.
    let all: Vec<ClipId> = s.project().tracks.iter().flat_map(|t| t.clips.iter().map(|c| c.id)).collect();
    s.edit(&Edit::Delete { clips: all, ripple: false }).unwrap();

    let c = s.open_changeset("First cut", "claude");
    s.propose(c, "Line 1", Intent::Place { media: talk, ranges: vec![(12.0, 14.0), (15.0, 16.0)], marks: vec![] }).unwrap();
    // Carries straight on from 16 s: no new clip, the last one grows.
    s.propose(c, "Line 2", Intent::Place { media: talk, ranges: vec![(16.0, 18.0)], marks: vec![] }).unwrap();
    // Sound alone goes on A1, after everything so far.
    s.propose(c, "Line 3", Intent::Place { media: voice, ranges: vec![(1.0, 2.4)], marks: vec![] }).unwrap();
    // And picture after that again.
    s.propose(c, "Line 4", Intent::Place { media: talk, ranges: vec![(3.0, 4.0)], marks: vec![] }).unwrap();
    s.apply_changeset(c, None).unwrap();

    let v = &track(s.project(), TrackKind::Video, 0).clips;
    let shown: Vec<(f64, f64, f64)> =
        v.iter().map(|c| (c.start.as_secs_f64(), c.source_in.as_secs_f64(), c.duration.as_secs_f64())).collect();
    assert_eq!(shown, vec![(0.0, 12.0, 2.0), (2.0, 15.0, 3.0), (6.4, 3.0, 1.0)]);
    assert!(v.iter().all(|c| c.sound));
    let a = &track(s.project(), TrackKind::Audio, 0).clips;
    assert_eq!(a.len(), 1);
    assert_eq!((a[0].start, a[0].source_in, a[0].duration), (secs(5.0), secs(1.0), secs(1.4)));

    // A range beyond the media's end has nothing to place.
    let c = s.open_changeset("More", "claude");
    let err = s.propose(c, "Off the end", Intent::Place { media: talk, ranges: vec![(40.0, 41.0)], marks: vec![] });
    assert!(matches!(err, Err(SessionError::Nothing(_))), "{err:?}");
}

#[test]
fn cue_classes_find_their_cue_by_its_words_and_conflict_when_it_goes() {
    use montague_lib::project::changeset::Intent;
    use montague_lib::project::{CueClass, CueEntry, CueKey, CueKind};
    let mut s = Session::default();
    let script = s.add_script("Launch", "Hi. _{beat}_ Then. _{beat}_ Done. _{end card}_").unwrap();
    let key = |text: &str, occurrence| CueKey { script, text: text.into(), occurrence };
    let class = |kind, hold| CueClass { kind, plan: "Hold".into(), hold, length: None };
    let c = s.open_changeset("Cues", "claude");
    s.propose(c, "Classify", Intent::SetCues { cues: vec![
        CueEntry { key: key("beat", 1), class: class(CueKind::Pacing, Some(0.8)) },
        CueEntry { key: key("end card", 0), class: class(CueKind::Card, None) },
    ] }).unwrap();
    // A cue the script hasn't got is refused.
    let missing = s.propose(c, "Classify", Intent::SetCues { cues: vec![CueEntry { key: key("beat", 2), class: class(CueKind::Pacing, None) }] });
    assert!(matches!(missing, Err(SessionError::Edit(EditError::UnknownCue(_)))), "{missing:?}");
    s.apply_changeset(c, None).unwrap();
    assert_eq!(s.project().cue_class(&key("beat", 1)).map(|k| k.hold), Some(Some(0.8)));
    assert!(s.project().cue_class(&key("beat", 0)).is_none());

    // A cue added before them leaves them as they were.
    s.type_script(script, "_{title}_ Hi. _{beat}_ Then. _{beat}_ Done. _{end card}_").unwrap();
    assert_eq!(s.project().cue_class(&key("end card", 0)).map(|k| k.kind), Some(CueKind::Card));

    // Rewording a cue an open proposal classifies makes it a conflict.
    let c = s.open_changeset("More", "claude");
    s.propose(c, "Title", Intent::SetCues { cues: vec![CueEntry { key: key("title", 0), class: class(CueKind::Text, None) }] }).unwrap();
    s.type_script(script, "_{title card}_ Hi. _{beat}_ Then. _{beat}_ Done. _{end card}_").unwrap();
    let conflict = s.changesets()[0].proposals[0].conflict.clone();
    assert!(conflict.as_deref().is_some_and(|c| c.contains("title")), "{conflict:?}");

    // Undo takes a classification back.
    s.reject_changeset(c).unwrap();
    while s.project().cue_class(&key("end card", 0)).is_some() {
        s.undo().expect("something to undo");
    }
}

#[test]
fn a_placeholder_waits_above_the_footage_until_a_shot_fills_it() {
    use montague_lib::project::changeset::{Intent, Mark};
    let mut s = Session::default();
    s.import(&[video("talk", 30.0), video("library", 12.0), music("song", 20.0)]).unwrap();
    let (talk, library, song) = (media_id(s.project(), "talk"), media_id(s.project(), "library"), media_id(s.project(), "song"));
    let all: Vec<ClipId> = s.project().tracks.iter().flat_map(|t| t.clips.iter().map(|c| c.id)).collect();
    s.edit(&Edit::Delete { clips: all, ripple: false }).unwrap();
    assert_eq!(s.project().tracks.iter().filter(|t| t.kind == TrackKind::Video).count(), 1);

    // A line from 10 s of the talk, with a shot wanted 1 s in, for 3 s.
    let c = s.open_changeset("First cut", "claude");
    let mark = Mark { at: 11.0, label: "screen recording: library".into(), cue: None, length: Some(3.0) };
    s.propose(c, "Line", Intent::Place { media: talk, ranges: vec![(10.0, 18.0)], marks: vec![mark] }).unwrap();
    s.apply_changeset(c, None).unwrap();
    let video: Vec<_> = s.project().tracks.iter().filter(|t| t.kind == TrackKind::Video).collect();
    assert_eq!(video.len(), 2, "a track above the footage for the shot");
    assert!(video[0].clips.is_empty() && video[0].name == "V2");
    let slot = s.project().markers[0].clone();
    assert_eq!(s.project().marker_times(&slot), vec![secs(1.0)]);
    assert!(!s.project().filled(&slot));

    // Words over it aren't the shot.
    s.edit(&Edit::AddTitle { at: 1.0, length: Some(3.0), style: TitleStyle::Caption, title: Box::default(), change: Default::default() }).unwrap();
    assert!(!s.project().filled(&slot));
    s.undo().unwrap();

    // Filling it puts the shot's picture there, for the placeholder's length.
    let c = s.open_changeset("Shots", "claude");
    let none = s.propose(c, "Song", Intent::Fill { marker: slot.id, media: song, from: 0.0 });
    assert!(none.is_err(), "sound alone can't fill a picture's place");
    s.propose(c, "Library", Intent::Fill { marker: slot.id, media: library, from: 2.0 }).unwrap();
    s.apply_changeset(c, None).unwrap();
    let shot = &s.project().tracks[0].clips[0];
    assert_eq!((shot.start, shot.source_in, shot.duration, shot.sound), (secs(1.0), secs(2.0), secs(3.0), false));
    assert!(s.project().filled(&slot));
}

#[test]
fn a_cut_can_be_brought_back_whole_or_in_part() {
    use montague_lib::project::changeset::Intent;
    use montague_lib::project::edit::cuts;
    let mut s = Session::default();
    s.import(&[video("talk", 10.0), music("song", 20.0)]).unwrap();
    let original = s.project().clone();
    let talk = media_id(&original, "talk");
    let c = s.open_changeset("Cut the silences", "agent");
    s.propose(c, "Cut", Intent::CutSource { media: talk, ranges: vec![(0.0, 1.0), (2.0, 3.0), (6.0, 8.0)] }).unwrap();
    s.apply_changeset(c, None).unwrap();

    // Each cut is still there to find, on the talk and on the music under it.
    let found = cuts(s.project());
    let talk_cuts: Vec<(f64, f64, f64)> = found
        .iter()
        .filter(|c| c.media == talk)
        .map(|c| (c.at.as_secs_f64(), c.from.as_secs_f64(), c.to.as_secs_f64()))
        .collect();
    assert_eq!(talk_cuts, vec![(0.0, 0.0, 1.0), (1.0, 2.0, 3.0), (4.0, 6.0, 8.0)]);
    assert!(found.iter().any(|c| c.media != talk && c.at == secs(4.0)), "the music was cut there too");

    // Half of the last cut: its first second comes back, and everything
    // after it moves along by a second on both tracks.
    s.edit(&Edit::Restore { media: talk, from: 6.0, to: 7.0, at: None }).unwrap();
    s.project().validate().unwrap();
    let length = |p: &Project, kind| track(p, kind, 0).clips.iter().map(|c| c.duration.0).sum::<i64>();
    assert_eq!(length(s.project(), TrackKind::Video), secs(7.0).0);
    assert_eq!(length(s.project(), TrackKind::Audio), secs(17.0).0);
    assert_eq!(s.undo().as_deref(), Some("Restore Cut"));

    // All of them: the timeline is as it was before the cut, clip for clip.
    for (from, to) in [(6.0, 8.0), (2.0, 3.0), (0.0, 1.0)] {
        s.edit(&Edit::Restore { media: talk, from, to, at: None }).unwrap();
        s.project().validate().unwrap();
    }
    let spans = |p: &Project| {
        p.tracks.iter().map(|t| t.clips.iter().map(|c| (c.media, c.start, c.source_in, c.duration)).collect::<Vec<_>>()).collect::<Vec<_>>()
    };
    assert_eq!(spans(s.project()), spans(&original));
    assert!(cuts(s.project()).iter().all(|c| c.media != talk), "nothing of the talk is cut now");

    // Nothing to bring back where nothing was cut.
    assert!(matches!(s.edit(&Edit::Restore { media: talk, from: 3.0, to: 4.0, at: None }), Err(SessionError::Nothing(_))));
}

#[test]
fn one_proposal_can_be_previewed_without_the_others() {
    use montague_lib::project::changeset::Intent;
    let mut s = Session::default();
    s.import(&[video("talk", 10.0)]).unwrap();
    let before = s.project().clone();
    let talk = media_id(&before, "talk");
    let c = s.open_changeset("Tidy", "agent");
    let one = s.propose(c, "Cut 2–3 s", Intent::CutSource { media: talk, ranges: vec![(2.0, 3.0)] }).unwrap();
    let two = s.propose(c, "Cut 6–8 s", Intent::CutSource { media: talk, ranges: vec![(6.0, 8.0)] }).unwrap();
    let staged = s.staged(c).unwrap().clone();
    let tail = clip_ids(&staged, TrackKind::Video)[2];
    let three = s.propose(c, "Drop the end", Intent::Edit { edit: Edit::Delete { clips: vec![tail], ripple: false } }).unwrap();

    let shown = |proposal| {
        let p = s.preview(c, proposal).unwrap();
        let length = track(&p.project, TrackKind::Video, 0).clips.iter().map(|c| c.duration.0).sum::<i64>();
        (Time(length), p.with_earlier)
    };
    assert_eq!(shown(Some(one)), (secs(9.0), false));
    assert_eq!(shown(Some(two)), (secs(8.0), false));
    assert_eq!(shown(None), (secs(5.0), false));
    // The third names a clip the second makes, so they come with it.
    assert_eq!(shown(Some(three)), (secs(5.0), true));
    assert_eq!(s.project(), &before, "looking changes nothing");
}

#[test]
fn the_same_stretch_cut_twice_comes_back_where_asked() {
    let mut s = Session::default();
    s.import(&[video("talk", 10.0)]).unwrap();
    s.import(&[video("talk", 10.0)]).unwrap();
    // Cut 2–3 s out of both copies.
    for at in [12.0, 2.0] {
        s.edit(&Edit::Split { at, clips: vec![] }).unwrap();
        s.edit(&Edit::Split { at: at + 1.0, clips: vec![] }).unwrap();
        let clip = track(s.project(), TrackKind::Video, 0).clips.iter().find(|c| c.start == secs(at)).unwrap().id;
        s.edit(&Edit::Delete { clips: vec![clip], ripple: true }).unwrap();
    }
    let second = track(s.project(), TrackKind::Video, 0).clips[2].media;
    s.edit(&Edit::Restore { media: second, from: 2.0, to: 3.0, at: Some(11.0) }).unwrap();
    let starts: Vec<f64> = track(s.project(), TrackKind::Video, 0).clips.iter().map(|c| c.start.as_secs_f64()).collect();
    assert_eq!(starts, vec![0.0, 2.0, 9.0], "the second copy is whole again, the first still cut");
}

#[test]
fn a_clip_lying_across_a_restored_cut_is_split_so_the_rest_stays_in_sync() {
    let mut s = Session::default();
    s.import(&[video("talk", 10.0)]).unwrap();
    s.edit(&Edit::Split { at: 4.0, clips: vec![] }).unwrap();
    s.edit(&Edit::Split { at: 6.0, clips: vec![] }).unwrap();
    let middle = clip_ids(s.project(), TrackKind::Video)[1];
    s.edit(&Edit::Delete { clips: vec![middle], ripple: true }).unwrap();
    // Music laid over the cut afterwards.
    s.import(&[music("song", 8.0)]).unwrap();
    let talk = media_id(s.project(), "talk");
    s.edit(&Edit::Restore { media: talk, from: 4.0, to: 6.0, at: None }).unwrap();
    s.project().validate().unwrap();
    let song: Vec<(f64, f64)> =
        track(s.project(), TrackKind::Audio, 0).clips.iter().map(|c| (c.start.as_secs_f64(), c.source_in.as_secs_f64())).collect();
    assert_eq!(song, vec![(0.0, 0.0), (6.0, 4.0)], "what played over the talk after the cut still does");
}

#[test]
fn restoring_the_end_of_a_clip_leaves_the_other_tracks_alone() {
    let mut s = Session::default();
    s.import(&[video("talk", 10.0), music("song", 20.0)]).unwrap();
    let clip = clip_ids(s.project(), TrackKind::Video)[0];
    s.edit(&Edit::Trim { clip, edge: Edge::End, to: 7.0 }).unwrap();
    let talk = media_id(s.project(), "talk");
    s.edit(&Edit::Restore { media: talk, from: 7.0, to: 10.0, at: None }).unwrap();
    assert_eq!(track(s.project(), TrackKind::Video, 0).clips[0].duration, secs(10.0));
    let song = &track(s.project(), TrackKind::Audio, 0).clips;
    assert_eq!((song.len(), song[0].duration), (1, secs(20.0)));
}

#[test]
fn a_restored_cut_keeps_each_sides_sound() {
    let mut s = Session::default();
    s.import(&[video("talk", 10.0)]).unwrap();
    s.edit(&Edit::Split { at: 4.0, clips: vec![] }).unwrap();
    s.edit(&Edit::Split { at: 6.0, clips: vec![] }).unwrap();
    let ids = clip_ids(s.project(), TrackKind::Video);
    s.edit(&Edit::Delete { clips: vec![ids[1]], ripple: true }).unwrap();
    s.edit(&Edit::DetachSound { clips: vec![ids[0]] }).unwrap();
    let talk = media_id(s.project(), "talk");
    s.edit(&Edit::Restore { media: talk, from: 4.0, to: 6.0, at: None }).unwrap();
    s.project().validate().unwrap();
    let clips: Vec<(f64, bool)> = track(s.project(), TrackKind::Video, 0).clips.iter().map(|c| (c.duration.as_secs_f64(), c.sound)).collect();
    assert_eq!(clips, vec![(6.0, false), (4.0, true)]);
}

/// One clip of `name`, as an edit names it.
fn spans(p: &Project, kind: TrackKind, n: usize) -> Vec<(f64, f64, f64)> {
    let r = |t: Time| (t.as_secs_f64() * 1000.0).round() / 1000.0;
    track(p, kind, n).clips.iter().map(|c| (r(c.start), r(c.end()), r(c.source_in))).collect()
}

#[test]
fn volume_and_fades_stay_at_the_clips_ends_when_it_is_cut() {
    let mut s = Session::default();
    s.import(&[video("a", 10.0)]).unwrap();
    let clip = clip_ids(s.project(), TrackKind::Video)[0];
    s.edit(&Edit::SetLevel { clips: vec![clip], gain: Some(-6.0), fade_in: Some(1.0), fade_out: Some(2.0), at: None }).unwrap();
    s.edit(&Edit::Split { at: 4.0, clips: vec![] }).unwrap();
    let levels = |s: &Session| -> Vec<(f64, f64, f64)> {
        track(s.project(), TrackKind::Video, 0)
            .clips
            .iter()
            .map(|c| (c.level.gain, c.level.fade_in.as_secs_f64(), c.level.fade_out.as_secs_f64()))
            .collect()
    };
    assert_eq!(levels(&s), [(-6.0, 1.0, 0.0), (-6.0, 0.0, 2.0)]);
    // One field at a time, held to what makes sense.
    let tail = clip_ids(s.project(), TrackKind::Video)[1];
    s.edit(&Edit::SetLevel { clips: vec![tail], gain: Some(900.0), fade_in: None, fade_out: Some(99.0), at: None }).unwrap();
    assert_eq!(levels(&s)[1], (24.0, 0.0, 6.0));
    s.undo();
    // Cut out of the middle and brought back, the clip is as it was.
    s.edit(&Edit::Trim { clip: tail, edge: Edge::Start, to: 6.0 }).unwrap();
    assert!(s.edit(&Edit::SetLevel { clips: vec![tail], gain: Some(f64::NAN), fade_in: None, fade_out: None, at: None }).is_err());
    s.project().validate().unwrap();
}

#[test]
fn restoring_a_cut_keeps_the_volume_and_fades() {
    let mut s = Session::default();
    s.import(&[video("a", 10.0)]).unwrap();
    let clip = clip_ids(s.project(), TrackKind::Video)[0];
    s.edit(&Edit::SetLevel { clips: vec![clip], gain: Some(-6.0), fade_in: Some(1.0), fade_out: Some(2.0), at: None }).unwrap();
    let before = track(s.project(), TrackKind::Video, 0).clips[0].clone();
    s.edit(&Edit::Split { at: 4.0, clips: vec![] }).unwrap();
    s.edit(&Edit::Split { at: 6.0, clips: vec![] }).unwrap();
    let middle = clip_ids(s.project(), TrackKind::Video)[1];
    s.edit(&Edit::Delete { clips: vec![middle], ripple: true }).unwrap();
    s.edit(&Edit::Restore { media: before.media, from: 4.0, to: 6.0, at: None }).unwrap();
    assert_eq!(track(s.project(), TrackKind::Video, 0).clips, [before]);
}

#[test]
fn pasting_replaces_what_is_there_and_inserting_makes_room() {
    let mut s = Session::default();
    s.import(&[video("a", 10.0), music("song", 10.0)]).unwrap();
    let t = track(s.project(), TrackKind::Video, 0);
    let clip = t.clips[0].clone();
    let copied = Copied { track: t.id, kind: TrackKind::Video, clip: montague_lib::project::Clip { duration: secs(2.0), ..clip } };
    s.edit(&Edit::Paste { clips: vec![copied.clone()], at: 5.0, insert: false }).unwrap();
    assert_eq!(spans(s.project(), TrackKind::Video, 0), [(0.0, 5.0, 0.0), (5.0, 7.0, 0.0), (7.0, 10.0, 7.0)]);
    assert_eq!(spans(s.project(), TrackKind::Audio, 0), [(0.0, 10.0, 0.0)]);
    s.undo();
    s.edit(&Edit::Paste { clips: vec![copied.clone()], at: 5.0, insert: true }).unwrap();
    assert_eq!(spans(s.project(), TrackKind::Video, 0), [(0.0, 5.0, 0.0), (5.0, 7.0, 0.0), (7.0, 12.0, 5.0)]);
    assert_eq!(spans(s.project(), TrackKind::Audio, 0), [(0.0, 5.0, 0.0), (7.0, 12.0, 5.0)], "the music stays with the picture");
    s.project().validate().unwrap();
    // Its track is gone: the first of its kind takes it.
    let lost = Copied { track: montague_lib::project::TrackId(12345), ..copied };
    s.edit(&Edit::Paste { clips: vec![lost.clone()], at: 20.0, insert: false }).unwrap();
    assert_eq!(spans(s.project(), TrackKind::Video, 0).last(), Some(&(20.0, 22.0, 0.0)));
    // Clips from two lost tracks stay on two.
    let from = |id| Copied { track: montague_lib::project::TrackId(id), ..lost.clone() };
    s.edit(&Edit::Paste { clips: vec![from(1), from(2)], at: 30.0, insert: false }).unwrap();
    for n in [0, 1] {
        assert_eq!(spans(s.project(), TrackKind::Video, n).last(), Some(&(30.0, 32.0, 0.0)));
    }
    s.undo();
    // Setting what is already so isn't an undo step.
    let clip = clip_ids(s.project(), TrackKind::Video)[0];
    s.edit(&Edit::SetLevel { clips: vec![clip], gain: Some(0.0), fade_in: None, fade_out: None, at: None }).unwrap();
    assert_eq!(s.undo().as_deref(), Some("Paste"));
}

#[test]
fn a_locked_track_stays_put_and_refuses_edits() {
    let mut s = Session::default();
    s.import(&[video("a", 10.0), music("song", 10.0)]).unwrap();
    let audio = track(s.project(), TrackKind::Audio, 0).id;
    let song = clip_ids(s.project(), TrackKind::Audio)[0];
    let lock = |locked| Edit::SetTrack { track: audio, name: None, muted: None, hidden: None, locked: Some(locked), duck: None };
    s.edit(&lock(true)).unwrap();
    s.edit(&Edit::Split { at: 4.0, clips: vec![] }).unwrap();
    let head = clip_ids(s.project(), TrackKind::Video)[0];
    s.edit(&Edit::Delete { clips: vec![head], ripple: true }).unwrap();
    assert_eq!(spans(s.project(), TrackKind::Video, 0), [(0.0, 6.0, 4.0)]);
    assert_eq!(spans(s.project(), TrackKind::Audio, 0), [(0.0, 10.0, 0.0)]);
    let refused = [
        Edit::Delete { clips: vec![song], ripple: false },
        Edit::Delete { clips: vec![song], ripple: true },
        Edit::Move { clips: vec![song], by: 1.0, track: None },
        Edit::Trim { clip: song, edge: Edge::End, to: 5.0 },
        Edit::SetLevel { clips: vec![song], gain: Some(-3.0), fade_in: None, fade_out: None, at: None },
        Edit::Split { at: 2.0, clips: vec![song] },
    ];
    for edit in refused {
        assert!(matches!(s.edit(&edit), Err(SessionError::Locked(_))), "{edit:?}");
    }
    // An agent can't get round it.
    let c = s.open_changeset("Cut", "agent");
    let cut = montague_lib::project::changeset::Intent::Edit { edit: Edit::Delete { clips: vec![song], ripple: false } };
    assert!(s.propose(c, "Drop the song", cut).is_err());
    s.edit(&lock(false)).unwrap();
    s.edit(&Edit::Delete { clips: vec![song], ripple: false }).unwrap();
}

#[test]
fn tracks_are_added_renamed_and_removed() {
    let mut s = Session::default();
    s.import(&[video("a", 4.0)]).unwrap();
    s.edit(&Edit::AddTrack { track: TrackKind::Video }).unwrap();
    s.edit(&Edit::AddTrack { track: TrackKind::Audio }).unwrap();
    let names: Vec<String> = s.project().tracks.iter().map(|t| t.name.clone()).collect();
    assert_eq!(names, ["V2", "V1", "A1", "A2"]);
    let v2 = s.project().tracks[0].id;
    s.edit(&Edit::SetTrack { track: v2, name: Some("  Titles ".into()), muted: Some(true), hidden: None, locked: None, duck: None }).unwrap();
    assert_eq!((s.project().tracks[0].name.as_str(), s.project().tracks[0].muted), ("Titles", true));
    s.undo();
    assert_eq!((s.project().tracks[0].name.as_str(), s.project().tracks[0].muted), ("V2", false));
    s.edit(&Edit::RemoveTrack { track: v2 }).unwrap();
    let v1 = s.project().tracks[0].id;
    assert!(s.edit(&Edit::RemoveTrack { track: v1 }).is_err(), "the last video track stays");
    s.undo();
    assert_eq!(s.project().tracks[0].id, v2);
}

#[test]
fn edits_read_as_the_ui_writes_them() {
    let edit: Edit = serde_json::from_str(r#"{"kind":"setLevel","clips":[7],"gain":-3,"fadeIn":0.5}"#).unwrap();
    assert_eq!(edit, Edit::SetLevel { clips: vec![ClipId(7)], gain: Some(-3.0), fade_in: Some(0.5), fade_out: None, at: None });
    // Projects saved before clips had levels and tracks had switches.
    let old = r#"{"id":1,"kind":"audio","name":"A1","clips":[{"id":2,"media":3,"start":0,"sourceIn":0,"duration":5}]}"#;
    let track: montague_lib::project::Track = serde_json::from_str(old).unwrap();
    assert!(!track.muted && !track.locked && track.clips[0].level == Default::default());
}

fn photo(name: &str) -> Probe {
    Probe { path: PathBuf::from(format!("/media/{name}.jpg")), has_audio: false, width: 4000, height: 3000, fps: 25.0, still: true, aspect: 4.0 / 3.0, ..video(name, 5.0) }
}

#[test]
fn placing_a_picture_changes_only_what_is_given() {
    let mut s = Session::default();
    s.import(&[video("a", 4.0), music("song", 4.0)]).unwrap();
    let id = clip_ids(s.project(), TrackKind::Video)[0];
    let song = clip_ids(s.project(), TrackKind::Audio)[0];
    let placement = |s: &Session| s.project().clip(id).unwrap().1.placement;
    let place = |change| Edit::Place { clips: vec![id, song], change, reset: false, at: None };
    s.edit(&place(PlacementChange { x: Some(0.25), scale: Some(0.5), ..Default::default() })).unwrap();
    s.edit(&place(PlacementChange { opacity: Some(0.5), rotation: Some(270.0), ..Default::default() })).unwrap();
    assert_eq!(placement(&s), Placement { x: 0.25, scale: 0.5, opacity: 0.5, rotation: -90.0, ..Default::default() });
    // Out of range is brought in; crops that would leave nothing leave some.
    let crop = |left, right| CropChange { left, right, ..Default::default() };
    s.edit(&place(PlacementChange { scale: Some(1e9), crop: crop(Some(0.8), None), ..Default::default() })).unwrap();
    s.edit(&place(PlacementChange { crop: crop(None, Some(0.8)), ..Default::default() })).unwrap();
    assert_eq!(placement(&s).crop.left, 0.8, "the other side stays");
    assert_eq!(placement(&s).scale, Placement::LARGEST);
    assert!(placement(&s).crop.left + placement(&s).crop.right < 1.0);
    assert!(s.edit(&place(PlacementChange { x: Some(f64::NAN), ..Default::default() })).is_err());
    // A split keeps it on both sides, and bringing a cut back does too.
    s.edit(&Edit::Split { at: 1.0, clips: vec![] }).unwrap();
    s.edit(&Edit::Split { at: 2.0, clips: vec![] }).unwrap();
    let middle = clip_ids(s.project(), TrackKind::Video)[1];
    s.edit(&Edit::Delete { clips: vec![middle], ripple: true }).unwrap();
    let media = s.project().clip(id).unwrap().1.media;
    s.edit(&Edit::Restore { media, from: 1.0, to: 2.0, at: None }).unwrap();
    let whole = track(s.project(), TrackKind::Video, 0);
    assert_eq!(whole.clips.len(), 1);
    assert_eq!(whole.clips[0].placement.opacity, 0.5);
    s.edit(&Edit::Place { clips: vec![id], change: Default::default(), reset: true, at: None }).unwrap();
    assert_eq!(placement(&s), Placement::default());
    let only_sound = Edit::Place { clips: vec![song], change: Default::default(), reset: true, at: None };
    assert!(matches!(s.edit(&only_sound), Err(SessionError::Nothing(_))));
    s.project().validate().unwrap();
}

#[test]
fn stills_are_as_long_as_they_are_dragged() {
    let mut s = Session::default();
    s.import(&[video("a", 4.0), photo("p")]).unwrap();
    assert_eq!(s.project().settings.width, 1280);
    let id = clip_ids(s.project(), TrackKind::Video)[1];
    let clip = |s: &Session| s.project().clip(id).unwrap().1.clone();
    assert_eq!((clip(&s).start.as_secs_f64(), clip(&s).end().as_secs_f64()), (4.0, 9.0));
    s.edit(&Edit::Trim { clip: id, edge: Edge::End, to: 60.0 }).unwrap();
    s.edit(&Edit::Trim { clip: id, edge: Edge::Start, to: 10.0 }).unwrap();
    s.edit(&Edit::Trim { clip: id, edge: Edge::Start, to: 4.0 }).unwrap();
    assert_eq!((clip(&s).start.as_secs_f64(), clip(&s).end().as_secs_f64()), (4.0, 60.0));
    s.edit(&Edit::Move { clips: vec![id], by: 5.0, track: None }).unwrap();
    s.edit(&Edit::Trim { clip: id, edge: Edge::Start, to: 5.0 }).unwrap();
    assert_eq!(clip(&s).start.as_secs_f64(), 5.0, "further back than it started");
    // What is trimmed off a still isn't a cut to bring back.
    s.edit(&Edit::Trim { clip: id, edge: Edge::End, to: 6.0 }).unwrap();
    assert!(s.snapshot().cuts.iter().all(|c| c.media != clip(&s).media));
    s.project().validate().unwrap();
}

#[test]
fn laying_on_top_uses_the_lowest_free_track_above() {
    let mut s = Session::default();
    s.import(&[video("a", 10.0)]).unwrap();
    s.import_on_top(&[photo("p"), photo("q")], 1.0).unwrap();
    // One after the other on one new track; nothing else moves.
    let video = |s: &Session| -> Vec<Vec<(f64, f64)>> {
        let tracks = s.project().tracks.iter().filter(|t| t.kind == TrackKind::Video);
        tracks.map(|t| t.clips.iter().map(|c| (c.start.as_secs_f64(), c.end().as_secs_f64())).collect()).collect()
    };
    assert_eq!(video(&s), [vec![(1.0, 6.0), (6.0, 11.0)], vec![(0.0, 10.0)]]);
    let media = s.project().media.values().find(|m| !m.still).unwrap().id;
    s.edit(&Edit::Overlay { media, at: 0.0, from: Some(2.0), length: Some(1.0) }).unwrap();
    assert_eq!(video(&s)[0][0], (0.0, 1.0));
    s.edit(&Edit::Overlay { media, at: 5.0, from: Some(9.0), length: None }).unwrap();
    assert_eq!(video(&s)[0], [(5.0, 6.0)], "a track of its own over a busy one");
    assert!(s.edit(&Edit::Overlay { media, at: 5.0, from: Some(10.0), length: None }).is_err());
    assert!(s.edit(&Edit::Overlay { media, at: 5.0, from: None, length: Some(1e12) }).is_err());
    assert_eq!(s.undo().as_deref(), Some("Add on Top"));
    s.project().validate().unwrap();
}

fn add_title(s: &mut Session, at: f64, text: &str) -> ClipId {
    let before: Vec<ClipId> = titles(s.project()).iter().map(|c| c.id).collect();
    let title = Box::new(says(text));
    s.edit(&Edit::AddTitle { at, length: None, style: TitleStyle::Title, title, change: Default::default() }).unwrap();
    titles(s.project()).iter().map(|c| c.id).find(|id| !before.contains(id)).expect("a new title")
}

fn titles(p: &Project) -> Vec<&Clip> {
    p.tracks.iter().flat_map(|t| &t.clips).filter(|c| c.title.is_some()).collect()
}

fn set_title(s: &mut Session, clips: &[ClipId], change: TitleChange) {
    s.edit(&Edit::SetTitle { clips: clips.to_vec(), change: Box::new(change) }).unwrap();
}

fn says(text: &str) -> TitleChange {
    TitleChange { text: Some(text.into()), ..Default::default() }
}

#[test]
fn titles_go_over_the_footage_and_are_edited_like_clips() {
    let mut s = Session::default();
    s.import(&[video("a", 10.0)]).unwrap();
    let id = add_title(&mut s, 2.0, "Hello");
    let p = s.project();
    p.validate().unwrap();
    let over = track(p, TrackKind::Video, 0);
    let clip = &over.clips[0];
    assert_eq!((over.name.as_str(), clip.id, clip.start, clip.duration), ("V2", id, secs(2.0), secs(4.0)));
    assert_eq!((clip.media, clip.sound), (MediaId::NONE, false));
    assert!(s.snapshot().cuts.is_empty(), "nothing was cut");

    // Any length, and each half of a split says the same until changed.
    s.edit(&Edit::Trim { clip: id, edge: Edge::Start, to: 0.0 }).unwrap();
    s.edit(&Edit::Trim { clip: id, edge: Edge::End, to: 60.0 }).unwrap();
    s.edit(&Edit::Split { at: 5.0, clips: vec![id] }).unwrap();
    let tail = titles(s.project())[1].id;
    set_title(&mut s, &[tail], says("Bye"));
    let texts = |s: &Session| titles(s.project()).iter().map(|c| c.title.as_ref().unwrap().text.clone()).collect::<Vec<_>>();
    assert_eq!(texts(&s), ["Hello", "Bye"]);
    assert!(s.snapshot().cuts.is_empty());

    // A copy is a title of its own.
    let on = track(s.project(), TrackKind::Video, 0).id;
    let copied = Copied { track: on, kind: TrackKind::Video, clip: titles(s.project())[0].clone() };
    s.edit(&Edit::Paste { clips: vec![copied], at: 100.0, insert: false }).unwrap();
    set_title(&mut s, &[id], says("Changed"));
    assert_eq!(texts(&s), ["Changed", "Bye", "Hello"]);
    s.project().validate().unwrap();

    // Footage isn't a title, and an audio track can't hold one.
    let footage = track(s.project(), TrackKind::Video, 1).clips[0].id;
    assert!(matches!(s.edit(&Edit::SetTitle { clips: vec![footage], change: Box::new(says("x")) }), Err(SessionError::Nothing(_))));
    let audio = track(s.project(), TrackKind::Audio, 0).id;
    assert!(s.edit(&Edit::Move { clips: vec![id], by: 0.0, track: Some(audio) }).is_err());
}

#[test]
fn quick_changes_to_titles_are_one_undo_step() {
    let mut s = Session::default();
    let (a, b) = (add_title(&mut s, 0.0, "A"), add_title(&mut s, 10.0, "B"));
    let sized = |size: f64| TitleChange { size: Some(size), ..Default::default() };
    set_title(&mut s, &[a], sized(0.2));
    let before = s.project().clone();
    for text in ["H", "He", "Hey"] {
        set_title(&mut s, &[a], says(text));
    }
    // One of them is this big already.
    set_title(&mut s, &[a, b], sized(0.2));
    set_title(&mut s, &[a, b], sized(0.3));
    s.undo().unwrap();
    let sizes: Vec<f64> = titles(s.project()).iter().map(|c| c.title.as_ref().unwrap().size).collect();
    assert_eq!(sizes, [0.2, Title::default().size], "both are back as they were");
    s.undo().unwrap();
    assert_eq!(*s.project(), before, "the typing was one step, apart from the size");
    // Nothing to change isn't an error or a step.
    let label = s.snapshot().undo.map(str::to_string);
    set_title(&mut s, &[a], says("A"));
    assert_eq!(s.snapshot().undo.map(str::to_string), label);
}

#[test]
fn a_title_is_saved_and_opened() {
    let dir = std::env::temp_dir().join(format!("montague-title-{}.montague", std::process::id()));
    let mut s = Session::default();
    add_title(&mut s, 1.0, "Kept 📚");
    let saved = s.prepare_save(Some(&dir)).unwrap();
    saved.write().unwrap();
    let opened = Session::open(&dir).unwrap();
    assert_eq!(opened.project(), s.project());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Two clips of a talk that meet at 4 s, 2 s of it cut out between them,
/// with a push between them.
fn pushed() -> (Session, Vec<ClipId>) {
    let mut s = Session::default();
    s.import(&[video("talk", 10.0)]).unwrap();
    let media = media_id(s.project(), "talk");
    let c = s.open_changeset("Cut", "agent");
    s.propose(c, "Cut", montague_lib::project::changeset::Intent::CutSource { media, ranges: vec![(4.0, 6.0)] }).unwrap();
    s.apply_changeset(c, None).unwrap();
    let ids: Vec<ClipId> = s.project().tracks[0].clips.iter().map(|c| c.id).collect();
    assert_eq!(ids.len(), 2);
    let transition = Some(NewTransition { kind: TransitionKind::Push, length: Some(1.0), direction: Default::default(), color: None });
    s.edit(&Edit::SetTransition { clips: vec![ids[1]], edge: Edge::Start, transition }).unwrap();
    (s, ids)
}

#[test]
fn detached_sounds_keep_a_crossfade_only_with_each_other() {
    let enters = |s: &Session| -> Vec<_> {
        s.project().tracks.iter().filter(|t| t.kind == TrackKind::Audio).flat_map(|t| &t.clips).map(|c| c.enter.map(|t| t.kind)).collect()
    };
    let (mut s, ids) = pushed();
    s.edit(&Edit::DetachSound { clips: vec![ids[1]] }).unwrap();
    assert_eq!(enters(&s), [None]);
    s.undo().unwrap();
    // Whichever way round they were selected.
    s.edit(&Edit::DetachSound { clips: vec![ids[1], ids[0]] }).unwrap();
    assert_eq!(enters(&s), [None, Some(TransitionKind::Dissolve)]);
    assert_eq!(s.project().tracks[0].clips[1].enter.map(|t| t.kind), Some(TransitionKind::Push));
}

#[test]
fn bringing_back_part_of_a_cut_keeps_its_transition() {
    let (mut s, _) = pushed();
    let media = media_id(s.project(), "talk");
    s.edit(&Edit::Restore { media, from: 5.0, to: 6.0, at: None }).unwrap();
    let clips = &s.project().tracks[0].clips;
    assert_eq!((clips.len(), clips[1].source_in, clips[1].duration), (2, secs(5.0), secs(5.0)));
    assert_eq!(clips[1].enter.map(|t| t.kind), Some(TransitionKind::Push));
    // All of it back leaves no cut to have one.
    s.edit(&Edit::Restore { media, from: 4.0, to: 5.0, at: None }).unwrap();
    let clips = &s.project().tracks[0].clips;
    assert_eq!((clips.len(), clips[0].enter, clips[0].exit), (1, None, None));
}

/// Start, end, and the media from and to, of the clips on a track.
fn plays(s: &Session, kind: TrackKind, n: usize) -> Vec<(f64, f64, f64, f64)> {
    let r = |t: Time| (t.as_secs_f64() * 1000.0).round() / 1000.0;
    track(s.project(), kind, n).clips.iter().map(|c| (r(c.start), r(c.end()), r(c.source_in), r(c.source_out()))).collect()
}

fn speed(s: &mut Session, clips: &[ClipId], speed: Option<f64>, reverse: Option<bool>, ripple: bool) -> Result<(), SessionError> {
    s.edit(&Edit::SetSpeed { clips: clips.to_vec(), speed, reverse, ripple })
}

#[test]
fn changing_speed_plays_the_same_part_and_moves_the_rest() {
    let (mut s, ids) = pushed(); // 0–4 of the talk, then 6–10.
    speed(&mut s, &ids[..1], Some(2.0), None, true).unwrap();
    assert_eq!(plays(&s, TrackKind::Video, 0), [(0.0, 2.0, 0.0, 4.0), (2.0, 6.0, 6.0, 10.0)]);
    speed(&mut s, &ids[..1], Some(0.5), None, true).unwrap();
    assert_eq!(plays(&s, TrackKind::Video, 0), [(0.0, 8.0, 0.0, 4.0), (8.0, 12.0, 6.0, 10.0)]);
    s.undo();
    // Backwards is as long.
    speed(&mut s, &ids[..1], None, Some(true), true).unwrap();
    assert_eq!(plays(&s, TrackKind::Video, 0), [(0.0, 2.0, 0.0, 4.0), (2.0, 6.0, 6.0, 10.0)]);
    assert_eq!(track(s.project(), TrackKind::Video, 0).clips[0].speed, Speed(-2000));
    s.undo();
    // With the rest left alone, it stops at the next one, backwards from
    // where it ended.
    speed(&mut s, &ids[..1], Some(1.0), Some(true), false).unwrap();
    assert_eq!(plays(&s, TrackKind::Video, 0), [(0.0, 2.0, 2.0, 4.0), (2.0, 6.0, 6.0, 10.0)]);
    assert!(speed(&mut s, &ids, Some(f64::NAN), None, true).is_err() && speed(&mut s, &ids, Some(0.0), None, true).is_err());
}

#[test]
fn picture_and_detached_sound_change_speed_together() {
    let (mut s, ids) = pushed();
    s.edit(&Edit::DetachSound { clips: ids.clone() }).unwrap();
    let all: Vec<ClipId> = s.project().tracks.iter().flat_map(|t| &t.clips).map(|c| c.id).collect();
    speed(&mut s, &all, Some(2.0), None, true).unwrap();
    let expected = [(0.0, 2.0, 0.0, 4.0), (2.0, 4.0, 6.0, 10.0)];
    assert_eq!(plays(&s, TrackKind::Video, 0), expected);
    assert_eq!(plays(&s, TrackKind::Audio, 0), expected);
}

#[test]
fn a_cut_can_be_brought_back_after_changing_speed() {
    let (mut s, ids) = pushed();
    speed(&mut s, &ids, Some(2.0), None, true).unwrap();
    let media = media_id(s.project(), "talk");
    s.edit(&Edit::Restore { media, from: 5.0, to: 6.0, at: None }).unwrap();
    // Whole frames of it, up to the clip after.
    assert_eq!(plays(&s, TrackKind::Video, 0), [(0.0, 2.0, 0.0, 4.0), (2.0, 4.48, 5.04, 10.0)]);
    s.undo().unwrap();
    s.edit(&Edit::Restore { media, from: 5.2, to: 6.0, at: None }).unwrap();
    assert_eq!(plays(&s, TrackKind::Video, 0), [(0.0, 2.0, 0.0, 4.0), (2.0, 4.4, 5.2, 10.0)]);
    s.edit(&Edit::Restore { media, from: 4.0, to: 5.2, at: None }).unwrap();
    assert_eq!(plays(&s, TrackKind::Video, 0), [(0.0, 5.0, 0.0, 10.0)]);
}

#[test]
fn agents_cut_the_right_words_at_any_speed() {
    let (mut s, ids) = pushed();
    speed(&mut s, &ids[..1], Some(2.0), Some(true), true).unwrap();
    let media = media_id(s.project(), "talk");
    let c = s.open_changeset("Cut", "agent");
    // Backwards at 2×, 0.8–2 s of the talk is on screen from 1 to 1.6 s.
    s.propose(c, "Cut", montague_lib::project::changeset::Intent::CutSource { media, ranges: vec![(0.8, 2.0)] }).unwrap();
    s.apply_changeset(c, None).unwrap();
    assert_eq!(plays(&s, TrackKind::Video, 0), [(0.0, 1.0, 2.0, 4.0), (1.0, 1.4, 0.0, 0.8), (1.4, 5.4, 6.0, 10.0)]);
}

#[test]
fn a_freeze_frame_holds_while_music_plays_on() {
    let (mut s, _) = pushed();
    s.import(&[music("song", 20.0)]).unwrap();
    s.edit(&Edit::Freeze { at: 1.0, length: Some(3.0), clip: None }).unwrap();
    assert_eq!(plays(&s, TrackKind::Video, 0), [(0.0, 1.0, 0.0, 1.0), (1.0, 4.0, 1.0, 1.0), (4.0, 7.0, 1.0, 4.0), (7.0, 11.0, 6.0, 10.0)]);
    assert_eq!(plays(&s, TrackKind::Audio, 0).len(), 1, "the music isn't split");
    let held = track(s.project(), TrackKind::Video, 0).clips[1].clone();
    assert!(held.speed.frozen() && !held.sound);
    // It can be any length, and has no speed or second freeze of its own.
    s.edit(&Edit::Trim { clip: held.id, edge: Edge::End, to: 2.0 }).unwrap();
    assert!(speed(&mut s, &[held.id], Some(2.0), None, true).is_err());
    assert!(s.edit(&Edit::Freeze { at: 1.5, length: None, clip: None }).is_err());
}

#[test]
fn picture_and_sound_cut_at_different_moments_change_speed_together() {
    // Picture 0–4, 4–10 and sound 0–6, 6–10, then more of both.
    let build = || {
        let mut s = Session::default();
        s.import(&[video("talk", 10.0)]).unwrap();
        let first = track(s.project(), TrackKind::Video, 0).clips[0].id;
        s.edit(&Edit::DetachSound { clips: vec![first] }).unwrap();
        s.import(&[video("more", 4.0)]).unwrap();
        let sound = track(s.project(), TrackKind::Audio, 0).clips[0].id;
        s.edit(&Edit::Split { at: 4.0, clips: vec![first] }).unwrap();
        s.edit(&Edit::Split { at: 6.0, clips: vec![sound] }).unwrap();
        let talk = media_id(s.project(), "talk");
        let ids: Vec<ClipId> = s.project().tracks.iter().flat_map(|t| &t.clips).filter(|c| c.media == talk).map(|c| c.id).collect();
        assert_eq!(ids.len(), 4);
        (s, ids)
    };
    let spans = |s: &Session, kind| plays(s, kind, 0).iter().map(|p| (p.0, p.1)).collect::<Vec<_>>();
    for (times, by) in [(2.0, 0.5), (0.5, 2.0)] {
        let (mut s, ids) = build();
        let before = s.project().clone();
        speed(&mut s, &ids, Some(times), None, true).unwrap();
        s.project().validate().unwrap();
        assert_eq!(spans(&s, TrackKind::Video), [(0.0, 4.0 * by), (4.0 * by, 10.0 * by), (10.0 * by, 10.0 * by + 4.0)], "{times}");
        assert_eq!(spans(&s, TrackKind::Audio), [(0.0, 6.0 * by), (6.0 * by, 10.0 * by)], "{times}");
        s.undo().unwrap();
        assert_eq!(s.project().tracks, before.tracks);
    }
}

#[test]
fn a_clip_too_short_for_a_speed_is_refused() {
    let (mut s, ids) = pushed();
    s.edit(&Edit::Trim { clip: ids[0], edge: Edge::End, to: 0.08 }).unwrap();
    for ripple in [true, false] {
        assert!(speed(&mut s, &ids[..1], Some(10.0), None, ripple).is_err());
    }
}

fn place(s: &mut Session, media: MediaId, at: Option<f64>, track: Option<TrackId>, insert: bool) -> Result<(), SessionError> {
    s.edit(&Edit::PlaceMedia { media, at, track, insert })
}

#[test]
fn files_join_the_project_and_go_on_the_timeline_later() {
    let spans = |s: &Session, kind, n| plays(s, kind, n).iter().map(|p| (p.0, p.1)).collect::<Vec<_>>();
    let mut s = Session::default();
    s.import_unplaced(&[video("talk", 10.0), music("song", 4.0)]).unwrap();
    assert!(s.project().tracks.iter().all(|t| t.clips.is_empty()));
    assert_eq!(s.project().media.len(), 2);
    let settings = s.project().settings.clone();
    // Nothing new is nothing to undo.
    s.import_unplaced(&[video("talk", 10.0)]).unwrap();
    s.undo().unwrap();
    assert!(s.project().media.is_empty());
    s.redo().unwrap();
    let (talk, song) = (media_id(s.project(), "talk"), media_id(s.project(), "song"));

    place(&mut s, talk, None, None, false).unwrap();
    assert_eq!(s.project().settings, settings, "the first file set the format already");
    // At a time, pictures go on top, and later files under them at the end.
    place(&mut s, talk, Some(2.0), None, false).unwrap();
    place(&mut s, talk, None, None, false).unwrap();
    assert_eq!(spans(&s, TrackKind::Video, 0), [(2.0, 12.0)]);
    assert_eq!(spans(&s, TrackKind::Video, 1), [(0.0, 10.0), (10.0, 20.0)]);
    s.undo().unwrap();
    s.undo().unwrap();
    // Inserted, it splits what is there and moves the rest; onto a track, it
    // replaces it.
    place(&mut s, talk, Some(4.0), None, true).unwrap();
    assert_eq!(spans(&s, TrackKind::Video, 0), [(0.0, 4.0), (4.0, 14.0), (14.0, 20.0)]);
    s.undo().unwrap();
    let v1 = track(s.project(), TrackKind::Video, 0).id;
    place(&mut s, talk, Some(4.0), Some(v1), false).unwrap();
    assert_eq!(spans(&s, TrackKind::Video, 0), [(0.0, 4.0), (4.0, 14.0)]);

    // Sound goes where there is room, on another track if need be.
    place(&mut s, song, Some(1.0), None, false).unwrap();
    place(&mut s, song, Some(3.0), None, false).unwrap();
    assert_eq!(spans(&s, TrackKind::Audio, 0), [(1.0, 5.0)]);
    assert_eq!(spans(&s, TrackKind::Audio, 1), [(3.0, 7.0)]);
    let a1 = track(s.project(), TrackKind::Audio, 0).id;
    assert!(place(&mut s, song, Some(0.0), Some(v1), false).is_err(), "sound on a video track");
    assert!(place(&mut s, song, Some(f64::NAN), None, false).is_err());
    s.edit(&Edit::SetTrack { track: a1, name: None, muted: None, hidden: None, locked: Some(true), duck: None }).unwrap();
    assert!(place(&mut s, song, Some(0.0), Some(a1), false).is_err(), "onto a locked track");
}

#[test]
fn files_leave_the_project_once_no_clip_uses_them() {
    let mut s = Session::default();
    s.import(&[video("talk", 10.0), video("spare", 5.0)]).unwrap();
    let (talk, spare) = (media_id(s.project(), "talk"), media_id(s.project(), "spare"));
    let clip = s.project().tracks[0].clips[1].id;
    assert!(s.edit(&Edit::RemoveMedia { media: vec![spare] }).is_err());
    s.edit(&Edit::Delete { clips: vec![clip], ripple: false }).unwrap();
    assert!(s.project().media.contains_key(&spare), "deleting its clips keeps the file");
    s.edit(&Edit::RemoveMedia { media: vec![spare] }).unwrap();
    assert_eq!(s.project().media.keys().collect::<Vec<_>>(), [&talk]);
    s.undo().unwrap();
    s.undo().unwrap();
    assert_eq!(s.project().tracks[0].clips[1].media, spare);
}

#[test]
fn moved_files_are_read_from_where_they_are_now() {
    let mut s = Session::default();
    s.import(&[video("talk", 10.0), video("broll", 5.0)]).unwrap();
    let (talk, broll) = (media_id(s.project(), "talk"), media_id(s.project(), "broll"));
    let before = s.project().clone();
    let at = |file: Probe, path: &str| Probe { path: path.into(), ..file };
    // The one asked for has to fit; the others found with it may not.
    assert!(s.relink(&[(talk, at(video("talk", 8.0), "/new/talk.mp4"))]).is_err());
    assert!(s.relink(&[(talk, music("talk", 10.0))]).is_err());
    assert_eq!(*s.project(), before);
    let files = [(talk, at(video("talk", 12.0), "/new/talk.mp4")), (broll, at(video("broll", 1.0), "/new/broll.mp4"))];
    assert_eq!(s.relink(&files).unwrap(), 1);
    assert_eq!(s.project().media[&talk].path, Path::new("/new/talk.mp4"));
    assert_eq!(s.project().media[&broll], before.media[&broll]);
    assert_eq!(s.project().tracks, before.tracks);
    s.project().validate().unwrap();
    s.undo().unwrap();
    assert_eq!(*s.project(), before);
    // The op itself refuses a file its clips don't fit, and changes nothing.
    let mut p = before.clone();
    let short = montague_lib::project::Media { duration: Time::from_secs_f64(1.0), ..p.media[&talk].clone() };
    assert!(p.apply(Op::SetMedia { media: short }).is_err());
    assert_eq!(p, before);
}

#[test]
fn a_file_too_short_for_its_markers_is_refused() {
    use montague_lib::project::changeset::{Intent, Mark};
    let mut s = Session::default();
    s.import(&[video("talk", 10.0)]).unwrap();
    let talk = media_id(s.project(), "talk");
    let c = s.open_changeset("Mark", "agent");
    let marks = vec![Mark { at: 9.0, label: "end card".into(), cue: None, length: None }];
    s.propose(c, "Mark", Intent::Place { media: talk, ranges: vec![(0.0, 1.0)], marks }).unwrap();
    s.apply_changeset(c, None).unwrap();
    let long = track(s.project(), TrackKind::Video, 0).clips[0].id;
    s.edit(&Edit::Trim { clip: long, edge: Edge::End, to: 2.0 }).unwrap();
    assert!(s.relink(&[(talk, video("shorter", 5.0))]).is_err());
    let short = montague_lib::project::Media { duration: secs(5.0), ..s.project().media[&talk].clone() };
    assert!(s.project().clone().apply(Op::SetMedia { media: short }).is_err());
    s.relink(&[(talk, video("longer", 11.0))]).unwrap();
    s.project().validate().unwrap();
}

#[test]
fn footage_goes_under_what_is_laid_over_it() {
    use montague_lib::project::changeset::Intent;
    let mut s = Session::default();
    s.import(&[video("talk", 10.0)]).unwrap();
    let talk = media_id(s.project(), "talk");
    s.edit(&Edit::Overlay { media: talk, at: 0.0, from: None, length: Some(2.0) }).unwrap();
    s.import(&[video("more", 4.0)]).unwrap();
    let c = s.open_changeset("Cut", "agent");
    s.propose(c, "Cut", Intent::Place { media: talk, ranges: vec![(1.0, 3.0)], marks: vec![] }).unwrap();
    s.apply_changeset(c, None).unwrap();
    assert_eq!(track(s.project(), TrackKind::Video, 0).clips.len(), 1);
    assert_eq!(plays(&s, TrackKind::Video, 1).iter().map(|p| (p.0, p.1)).collect::<Vec<_>>(), [(0.0, 10.0), (10.0, 14.0), (14.0, 16.0)]);
}

#[test]
fn the_project_keeps_the_size_and_rate_the_user_picks() {
    let mut s = Session::default();
    let rate = Rate { num: 60, den: 1 };
    s.edit(&Edit::SetFormat { width: 1080, height: 1920, rate }).unwrap();
    // The first video would set them otherwise.
    s.import(&[video("talk", 10.0)]).unwrap();
    let now = &s.project().settings;
    assert_eq!((now.width, now.height, now.rate), (1080, 1920, rate));
    let tracks = s.project().tracks.clone();
    s.edit(&Edit::SetFormat { width: 1920, height: 1080, rate: Rate { num: 24000, den: 1001 } }).unwrap();
    assert_eq!(s.project().tracks, tracks, "clips keep their times");
    for (width, height, rate) in [(0, 1080, rate), (1921, 1080, rate), (1920, 9000, rate), (1920, 1080, Rate { num: 7, den: 0 }), (1920, 1080, Rate { num: 1000, den: 1 })] {
        assert!(s.edit(&Edit::SetFormat { width, height, rate }).is_err());
    }
    s.undo().unwrap();
    s.undo().unwrap();
    s.undo().unwrap();
    assert!(!s.project().settings.chosen);
    s.import(&[video("talk", 10.0)]).unwrap();
    assert_eq!(s.project().settings.width, 1280);
}

#[test]
fn colours_change_and_come_back() {
    use montague_lib::project::{Grade, GradeChange, Lut};
    let mut s = Session::default();
    s.import(&[video("a", 4.0)]).unwrap();
    let id = clip_ids(s.project(), TrackKind::Video)[0];
    let grade = |s: &Session| s.project().clip(id).unwrap().1.grade.clone();
    let edit = |change: GradeChange, reset: bool| Edit::Grade { clips: vec![id], change, reset, at: None };
    s.edit(&edit(GradeChange { exposure: Some(9.0), contrast: Some(0.2), ..Default::default() }, false)).unwrap();
    let lut = Lut { path: "/luts/Warm.cube".into(), amount: 0.8 };
    s.edit(&edit(GradeChange { lut: Some(Some(lut.clone())), saturation: Some(-0.5), ..Default::default() }, false)).unwrap();
    assert_eq!(grade(&s), Grade { exposure: Grade::MOST_STOPS, contrast: 0.2, saturation: -0.5, lut: Some(lut), ..Default::default() });
    assert!(s.edit(&edit(GradeChange { tint: Some(f64::NAN), ..Default::default() }, false)).is_err());

    // Both halves of a split keep it, and so does what a cut took out.
    let clips = |s: &Session| track(s.project(), TrackKind::Video, 0).clips.clone();
    for at in [1.0, 2.0] {
        s.edit(&Edit::Split { at, clips: vec![] }).unwrap();
    }
    assert!(clips(&s).len() == 3 && clips(&s).iter().all(|c| c.grade == grade(&s)));
    s.edit(&Edit::Delete { clips: vec![clips(&s)[1].id], ripple: true }).unwrap();
    s.edit(&Edit::Restore { media: clips(&s)[0].media, from: 1.0, to: 1.5, at: None }).unwrap();
    assert_eq!((clips(&s).len(), clips(&s)[0].duration), (2, secs(1.5)), "back on the end of the first");
    assert!(clips(&s).iter().all(|c| c.grade == grade(&s)));

    // Null takes the LUT off, and leaving it out doesn't.
    let from_ui = |json: &str| serde_json::from_str::<GradeChange>(json).unwrap();
    assert_eq!(from_ui("{}").lut, None);
    assert_eq!(from_ui(r#"{"lut":null}"#).lut, Some(None));
    s.edit(&edit(from_ui(r#"{"lut":null}"#), false)).unwrap();
    assert_eq!((grade(&s).lut, grade(&s).contrast), (None, 0.2));
    s.edit(&edit(GradeChange::default(), true)).unwrap();
    assert!(grade(&s).is_neutral());
    s.undo().unwrap();
    assert_eq!(grade(&s).contrast, 0.2);
}

#[test]
fn a_clip_slips_over_its_media_and_stays_where_it_is() {
    let mut s = Session::default();
    s.import(&[video("a", 10.0)]).unwrap();
    s.edit(&Edit::Split { at: 4.0, clips: vec![] }).unwrap();
    s.edit(&Edit::Split { at: 6.0, clips: vec![] }).unwrap();
    let ids = clip_ids(s.project(), TrackKind::Video);
    let get = |s: &Session, id| s.project().clip(id).unwrap().1.clone();
    let others = |s: &Session| (get(s, ids[0]), get(s, ids[2]));
    let before = others(&s);

    s.edit(&Edit::Slip { clips: vec![ids[1]], by: 1.6 }).unwrap();
    let c = get(&s, ids[1]);
    assert_eq!((c.start, c.duration, c.source_in), (secs(4.0), secs(2.0), secs(5.6)));
    // No further than the file goes, either way.
    s.edit(&Edit::Slip { clips: vec![ids[1]], by: 50.0 }).unwrap();
    assert_eq!(get(&s, ids[1]).source_out(), secs(10.0));
    assert!(s.edit(&Edit::Slip { clips: vec![ids[1]], by: 1.0 }).is_err());
    s.edit(&Edit::Slip { clips: vec![ids[1]], by: -50.0 }).unwrap();
    assert_eq!(get(&s, ids[1]).source_in, Time::ZERO);
    assert_eq!(others(&s), before);

    // Together they go as far as the first to run out: the last has nothing
    // after it.
    assert!(s.edit(&Edit::Slip { clips: vec![ids[1], ids[2]], by: 1.0 }).is_err());
    s.edit(&Edit::Slip { clips: vec![ids[2], ids[0]], by: -1.0 }).unwrap_err();

    // Backwards and at twice the speed, a later moment is an earlier one of
    // the file.
    s.edit(&Edit::Slip { clips: vec![ids[1]], by: 4.0 }).unwrap();
    s.edit(&Edit::SetSpeed { clips: vec![ids[1]], speed: Some(2.0), reverse: Some(true), ripple: true }).unwrap();
    let was = get(&s, ids[1]);
    s.edit(&Edit::Slip { clips: vec![ids[1]], by: 0.4 }).unwrap();
    let c = get(&s, ids[1]);
    assert_eq!((c.start, c.duration, c.source_in), (was.start, was.duration, was.source_in - secs(0.8)));
    s.project().validate().unwrap();

    s.edit(&Edit::AddTitle { at: 0.0, length: None, style: TitleStyle::Card, title: Box::default(), change: PlacementChange::default() }).unwrap();
    let title = s.project().tracks.iter().flat_map(|t| &t.clips).find(|c| c.title.is_some()).unwrap().id;
    assert!(s.edit(&Edit::Slip { clips: vec![title], by: 1.0 }).is_err());
    assert!(s.edit(&Edit::Slip { clips: vec![], by: 1.0 }).is_err());
    assert!(s.edit(&Edit::Slip { clips: vec![ids[1]], by: f64::NAN }).is_err());
}

#[test]
fn a_cut_rolls_between_two_clips() {
    let mut s = Session::default();
    s.import(&[video("a", 4.0), video("b", 4.0), video("c", 4.0)]).unwrap();
    let [a, b, c] = clip_ids(s.project(), TrackKind::Video)[..] else { panic!("three clips") };
    let get = |s: &Session, id| s.project().clip(id).unwrap().1.clone();
    // All of both shows, so there is nothing to uncover.
    assert!(s.edit(&Edit::Roll { clip: a, to: 5.0 }).is_err());
    assert!(s.edit(&Edit::Roll { clip: a, to: 3.0 }).is_err());

    s.edit(&Edit::Slip { clips: vec![b], by: 1.0 }).unwrap_err();
    s.edit(&Edit::Trim { clip: b, edge: Edge::Start, to: 5.0 }).unwrap();
    s.edit(&Edit::Move { clips: vec![b, c], by: -1.0, track: None }).unwrap();
    let last = get(&s, c);
    // b has a second before what shows, and a has no more.
    s.edit(&Edit::Roll { clip: a, to: 0.5 }).unwrap();
    let (x, y) = (get(&s, a), get(&s, b));
    assert_eq!((x.end(), y.start, y.source_in, y.end()), (secs(3.0), secs(3.0), Time::ZERO, secs(7.0)));
    s.edit(&Edit::Roll { clip: a, to: 9.0 }).unwrap();
    let (x, y) = (get(&s, a), get(&s, b));
    assert_eq!((x.end(), y.start, y.source_in, y.end()), (secs(4.0), secs(4.0), secs(1.0), secs(7.0)));
    assert_eq!(get(&s, c), last, "what follows stays");
    assert_eq!(s.undo().as_deref(), Some("Move Cut"));

    assert!(s.edit(&Edit::Roll { clip: c, to: 8.0 }).is_err(), "nothing follows the last");
    // A cut can't take all of a clip.
    s.edit(&Edit::Split { at: 5.0, clips: vec![] }).unwrap();
    s.edit(&Edit::Roll { clip: b, to: 0.0 }).unwrap();
    assert_eq!(get(&s, b).duration, s.project().settings.rate.frame());
    s.project().validate().unwrap();
}

#[test]
fn nudges_go_by_frames_and_are_undone_together() {
    let mut s = Session::default();
    s.import(&[video("a", 4.0)]).unwrap();
    let [a] = clip_ids(s.project(), TrackKind::Video)[..] else { panic!("a clip") };
    let get = |s: &Session| s.project().clip(a).unwrap().1.clone();
    let nudge = |frames, slip| Edit::Nudge { clips: vec![a], frames, slip };
    for _ in 0..3 {
        s.edit(&nudge(1, false)).unwrap();
    }
    s.edit(&nudge(10, false)).unwrap();
    assert_eq!(get(&s).start, secs(13.0 / 25.0));
    assert_eq!(s.undo().as_deref(), Some("Nudge"));
    assert_eq!(get(&s).start, Time::ZERO);
    assert_eq!(s.redo().as_deref(), Some("Nudge"));
    assert_eq!(get(&s).start, secs(13.0 / 25.0));
    s.undo();
    assert!(s.edit(&nudge(-1, false)).is_err(), "not before the start");

    s.edit(&Edit::Trim { clip: a, edge: Edge::End, to: 2.0 }).unwrap();
    s.edit(&nudge(1, true)).unwrap();
    s.edit(&nudge(1, true)).unwrap();
    s.edit(&nudge(1, false)).unwrap();
    assert_eq!((get(&s).start, get(&s).source_in), (secs(0.04), secs(0.08)));
    // Slipping it is another step than moving it.
    assert_eq!((s.undo().as_deref(), s.undo().as_deref()), (Some("Nudge"), Some("Slip")));
    assert_eq!((get(&s).start, get(&s).source_in), (Time::ZERO, Time::ZERO));
}

#[test]
fn markers_stay_with_the_footage() {
    let mut s = Session::default();
    s.import(&[video("a", 10.0), video("b", 4.0)]).unwrap();
    let add = |s: &mut Session, at, label: Option<&str>| s.edit(&Edit::AddMarker { at, media: None, label: label.map(Into::into) });
    let shown = |s: &Session| s.project().markers.iter().map(|m| (m.label.clone(), s.project().marker_times(m).iter().map(|t| t.as_secs_f64()).collect::<Vec<_>>())).collect::<Vec<_>>();
    add(&mut s, 5.0, None).unwrap();
    add(&mut s, 11.0, Some(" Good bit ")).unwrap();
    assert!(add(&mut s, 5.0, Some("again")).is_err(), "one at a moment");
    assert!(add(&mut s, 14.0, None).is_err(), "nothing plays there");
    assert_eq!(shown(&s), [("Marker 1".into(), vec![5.0]), ("Good bit".into(), vec![11.0])]);

    // Cut before them, they move along.
    s.edit(&Edit::Split { at: 2.0, clips: vec![] }).unwrap();
    let first = clip_ids(s.project(), TrackKind::Video)[0];
    s.edit(&Edit::Delete { clips: vec![first], ripple: true }).unwrap();
    assert_eq!(shown(&s), [("Marker 1".into(), vec![3.0]), ("Good bit".into(), vec![9.0])]);

    let id = s.project().markers[0].id;
    s.edit(&Edit::SetMarker { marker: id, label: Some("Start here".into()), to: None }).unwrap();
    s.edit(&Edit::SetMarker { marker: id, label: None, to: Some(10.0) }).unwrap();
    let moved = s.project().markers.iter().find(|m| m.id == id).unwrap();
    assert_eq!((moved.label.as_str(), moved.at), ("Start here", secs(2.0)), "onto the other file");
    assert!(s.edit(&Edit::SetMarker { marker: id, label: None, to: Some(9.0) }).is_err());
    assert_eq!(s.undo().as_deref(), Some("Move Marker"));
    assert_eq!(s.project().markers.iter().find(|m| m.id == id).unwrap().at, secs(5.0));
    s.edit(&Edit::RemoveMarker { marker: id }).unwrap();
    assert!(s.edit(&Edit::RemoveMarker { marker: id }).is_err());

    // By a file's own time, as the agent does, and with its sound detached.
    let media = track(s.project(), TrackKind::Video, 0).clips[0].media;
    s.edit(&Edit::AddMarker { at: 6.0, media: Some(media), label: None }).unwrap();
    assert!(s.edit(&Edit::AddMarker { at: 60.0, media: Some(media), label: None }).is_err());
    let clip = clip_ids(s.project(), TrackKind::Video)[0];
    s.edit(&Edit::DetachSound { clips: vec![clip] }).unwrap();
    add(&mut s, 1.0, Some("Detached")).unwrap();
    assert_eq!(shown(&s).last().unwrap(), &("Detached".into(), vec![1.0]));
    // Backwards, at the very start.
    s.edit(&Edit::SetSpeed { clips: vec![clip], speed: None, reverse: Some(true), ripple: true }).unwrap();
    s.project().validate().unwrap();
}

#[test]
fn how_far_a_track_is_lowered_is_saved_and_undone() {
    let mut s = Session::default();
    let track = s.project().tracks.iter().find(|t| t.kind == TrackKind::Audio).unwrap().id;
    let duck = |s: &mut Session, by| s.edit(&Edit::SetTrack { track, name: None, muted: None, hidden: None, locked: None, duck: Some(by) });
    let now = |s: &Session| s.project().track(track).unwrap().duck;
    duck(&mut s, 12.0).unwrap();
    assert_eq!(now(&s), 12.0);
    duck(&mut s, 99.0).unwrap();
    assert_eq!(now(&s), montague_lib::project::Track::MOST_DUCK);
    duck(&mut s, -3.0).unwrap();
    assert_eq!(now(&s), 0.0);
    assert!(duck(&mut s, f64::NAN).is_err());
    s.undo().unwrap();
    s.undo().unwrap();
    assert_eq!(now(&s), 12.0);
    // Other switches leave it, and it is saved.
    s.edit(&Edit::SetTrack { track, name: None, muted: Some(true), hidden: None, locked: None, duck: None }).unwrap();
    let saved = serde_json::to_value(s.project()).unwrap();
    let back: montague_lib::project::Project = serde_json::from_value(saved).unwrap();
    assert_eq!(back.track(track).unwrap().duck, 12.0);
}
