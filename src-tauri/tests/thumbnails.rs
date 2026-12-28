//! Headless tests of thumbnails: single pictures made from frames of the
//! video, with everything on them a still layer, and written as images.

use std::path::{Path, PathBuf};
use std::process::Command;

use montague_lib::index::stills;
use montague_lib::project::changeset::Intent;
use montague_lib::project::session::{Edit, PlacementChange, Probe, Session, SessionError};
use montague_lib::project::thumbnail::SIZE;
use montague_lib::project::{Clip, Project, ShortId, Speed, Time, TitleChange, TitleStyle, TrackKind};
use montague_lib::thumbnail::write;

fn video(path: &str, secs: f64) -> Probe {
    Probe { path: PathBuf::from(path), duration: Time::from_secs_f64(secs), has_video: true, has_audio: true, width: 1920, height: 1080, fps: 30.0, still: false, aspect: 16.0 / 9.0 }
}

fn make(at: Option<f64>) -> Edit {
    Edit::MakeThumbnail { name: None, at, media: None, like: None }
}

fn title(text: &str) -> Edit {
    let title = Box::new(TitleChange { text: Some(text.into()), ..TitleChange::default() });
    Edit::AddTitle { at: 2.5, length: None, style: TitleStyle::Title, title, change: PlacementChange::default() }
}

/// Every layer, top first, after checking that it is one.
fn layers(p: &Project) -> Vec<&Clip> {
    p.validate().unwrap();
    assert!(p.on_thumbnail());
    for t in &p.tracks {
        assert_eq!(t.kind, TrackKind::Video);
        assert!(t.clips.len() <= 1, "{} has {} clips", t.name, t.clips.len());
    }
    let clips: Vec<&Clip> = p.tracks.iter().flat_map(|t| &t.clips).collect();
    for c in &clips {
        assert_eq!((c.start, c.duration, c.sound, c.keys.is_empty()), (Time::ZERO, Time::from_secs_f64(5.0), false, true));
        assert!(p.is_still(c) || c.speed == Speed::FROZEN);
    }
    clips
}

#[test]
fn a_thumbnail_is_the_frame_at_the_playhead() {
    let mut s = Session::default();
    s.import(&[video("/media/talk.mp4", 20.0)]).unwrap();
    s.edit(&Edit::Trim { clip: s.project().tracks[0].clips[0].id, edge: montague_lib::project::edit::Edge::Start, to: 4.0 }).unwrap();
    s.edit(&title("In the video")).unwrap();
    let full = s.project().clone();
    let at = full.tracks.iter().flat_map(|t| &t.clips).find(|c| c.title.is_none()).unwrap().start.as_secs_f64() + 3.0;
    s.edit(&make(Some(at))).unwrap();

    let p = s.project();
    assert_eq!((p.settings.width, p.settings.height), SIZE);
    let found = layers(p);
    assert_eq!(found.len(), 1, "the footage, without the title over it");
    assert!((found[0].source_in.as_secs_f64() - 7.0).abs() < 1e-6, "{}", found[0].source_in.as_secs_f64());
    assert_eq!(p.short(p.on.unwrap()).unwrap().name, "Thumbnail");

    // It isn't a short to export, and one undo takes it back.
    assert!(montague_lib::export::shorts(p, Path::new("/out"), Default::default()).is_empty());
    s.undo().unwrap();
    assert_eq!(s.project().tracks, full.tracks);
    assert!(s.project().shorts.is_empty());

    // Past the end there is nothing to show, and it is blank.
    s.edit(&make(Some(500.0))).unwrap();
    assert!(layers(s.project()).is_empty());
}

#[test]
fn what_is_put_on_a_thumbnail_becomes_a_layer() {
    let mut s = Session::default();
    s.import(&[video("/media/talk.mp4", 20.0)]).unwrap();
    let talk = *s.project().media.keys().next().unwrap();
    s.edit(&make(Some(1.0))).unwrap();
    s.edit(&title("RIP Kindle")).unwrap();
    s.edit(&Edit::Overlay { media: talk, at: 0.0, from: Some(12.0), length: None }).unwrap();
    // Files come in as layers too, half way through.
    s.import(&[video("/media/more.mp4", 8.0)]).unwrap();
    let p = s.project();
    let found = layers(p);
    let holds: Vec<Option<f64>> = found.iter().map(|c| c.title.is_none().then(|| c.source_in.as_secs_f64())).collect();
    assert_eq!(holds, [Some(4.0), Some(12.0), None, Some(1.0)]);

    // To the front, and one taken off without leaving an empty track.
    let words = p.tracks[2].id;
    let (more, name) = (found[0].id, found[2].id);
    s.edit(&Edit::MoveTrack { track: words, index: 0 }).unwrap();
    assert_eq!(layers(s.project())[0].id, name);
    s.edit(&Edit::Delete { clips: vec![more], ripple: false }).unwrap();
    assert_eq!((layers(s.project()).len(), s.project().tracks.len()), (3, 3));

    // Another frame, no later than the last there is.
    let held = layers(s.project())[1].id;
    for (at, want) in [(3.25, 3.25), (99.0, 20.0 - 1.0 / 30.0)] {
        s.edit(&Edit::PickFrame { clip: held, at }).unwrap();
        let now = s.project().clip(held).unwrap().1.source_in.as_secs_f64();
        assert!((now - want).abs() < 1e-6, "{now}, not {want}");
    }
    assert!(s.edit(&Edit::PickFrame { clip: name, at: 1.0 }).is_err());

    // Copies are layers of their own, as are files wherever they are put.
    let copied: Vec<_> = s.project().tracks.iter().flat_map(|t| t.clips.iter().map(|c| montague_lib::project::session::Copied { track: t.id, kind: t.kind, clip: c.clone() })).collect();
    for insert in [false, true] {
        s.edit(&Edit::Paste { clips: Clone::clone(&copied), at: 2.5, insert }).unwrap();
        assert_eq!(layers(s.project()).len(), 6);
        s.undo().unwrap();
    }
    for (at, track) in [(None, None), (Some(0.0), None), (Some(2.5), Some(s.project().tracks[0].id))] {
        s.edit(&Edit::PlaceMedia { media: talk, at, track, insert: at.is_some() }).unwrap();
        assert_eq!(layers(s.project()).len(), 4);
        s.undo().unwrap();
    }

    // What is about time or sound isn't done.
    let before = s.project().clone();
    for edit in [
        Edit::Split { at: 2.5, clips: vec![] },
        Edit::Freeze { at: 2.5, length: None, clip: None },
        Edit::AddTrack { track: TrackKind::Audio },
        Edit::SetFormat { width: 1920, height: 1080, rate: before.settings.rate },
    ] {
        assert!(matches!(s.edit(&edit), Err(SessionError::Nothing(_))), "{edit:?}");
    }
    let song = Probe { has_video: false, ..video("/media/song.mp3", 30.0) };
    assert!(s.import(&[song]).is_err());
    assert_eq!(*s.project(), before);

    // Down to nothing, there is a track to start again on.
    let all = layers(s.project()).iter().map(|c| c.id).collect();
    s.edit(&Edit::Delete { clips: all, ripple: false }).unwrap();
    assert_eq!((layers(s.project()).len(), s.project().tracks.len()), (0, 1));
}

#[test]
fn variants_are_copies_and_a_shorts_frame_is_refilled() {
    let mut s = Session::default();
    s.import(&[video("/media/talk.mp4", 20.0)]).unwrap();
    s.edit(&make(Some(1.0))).unwrap();
    s.edit(&title("One")).unwrap();
    let first = s.project().on.unwrap();
    let like = Edit::MakeThumbnail { name: None, at: None, media: None, like: Some(first) };
    s.edit(&like).unwrap();
    let second = s.project().on.unwrap();
    assert_eq!(s.project().short(second).unwrap().name, "Thumbnail 2");
    let mut was = s.project().clone();
    was.open(Some(first)).unwrap();
    let words = |p: &Project| layers(p).iter().map(|c| (c.title.as_ref().map(|t| t.text.clone()), c.source_in)).collect::<Vec<_>>();
    assert_eq!(words(&was), words(s.project()));
    // From another timeline too, and only of a thumbnail.
    s.open_timeline(None).unwrap();
    s.edit(&like).unwrap();
    assert_eq!(words(s.project()), words(&was));
    s.open_timeline(None).unwrap();
    s.edit(&Edit::MakeShort { ranges: vec![(2.0, 6.0)], name: None }).unwrap();
    let short = s.project().on.unwrap();
    assert!(s.edit(&Edit::MakeThumbnail { name: None, at: None, media: None, like: Some(short) }).is_err());

    // The short shows part of a wide picture, and the thumbnail all of it.
    s.edit(&make(Some(1.0))).unwrap();
    let p = s.project();
    let c = layers(p)[0];
    assert!((c.placement.scale - 1.0).abs() < 1e-9 && c.placement.x == 0.0, "{:?}", c.placement);
    assert!((c.source_in.as_secs_f64() - 3.0).abs() < 1e-6);
}

#[test]
fn an_agents_thumbnail_waits_to_be_kept() {
    let mut s = Session::default();
    s.import(&[video("/media/talk.mp4", 20.0)]).unwrap();
    let talk = *s.project().media.keys().next().unwrap();
    let c = s.open_changeset("Close up", "agent");
    let edit = Edit::MakeThumbnail { name: Some("Close up".into()), at: Some(7.0), media: Some(talk), like: None };
    s.propose(c, "Their face says it", Intent::Edit { edit }).unwrap();
    s.propose(c, "Words", Intent::Edit { edit: title("Gone") }).unwrap();
    let made = s.changesets()[0].makes.clone().unwrap();
    assert!(made.thumbnail && s.changesets()[0].makes_short());
    assert_eq!(layers(s.staged(c).unwrap()).len(), 2);
    assert!(s.project().shorts.is_empty());
    // The project moving on underneath leaves it the same thumbnail.
    s.import(&[video("/media/more.mp4", 8.0)]).unwrap();
    s.apply_changeset(c, None).unwrap();
    let id: ShortId = s.project().shorts[0].id;
    assert_eq!(id, made.id);
    s.open_timeline(Some(id)).unwrap();
    assert_eq!(layers(s.project()).len(), 2);
}

#[test]
fn it_is_written_as_the_preview_shows_it() {
    if !Command::new("ffmpeg").arg("-version").output().is_ok_and(|o| o.status.success()) {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("montague-thumbnails-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // Red for two seconds, and then blue.
    let source = dir.join("source.mp4");
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "color=red:s=640x360:r=30:d=2,format=yuv420p[a];color=blue:s=640x360:r=30:d=2,format=yuv420p[b];[a][b]concat"])
        .args(["-c:v", "libx264", "-preset", "ultrafast"])
        .arg(&source)
        .status()
        .unwrap();
    assert!(status.success());
    let mut s = Session::default();
    s.import(&[Probe { has_audio: false, width: 640, height: 360, ..video(source.to_str().unwrap(), 4.0) }]).unwrap();
    s.edit(&make(Some(3.0))).unwrap();
    let middle = |path: &Path| -> (u32, u32, [u8; 3]) {
        let raw = Command::new("ffmpeg").args(["-hide_banner", "-loglevel", "error", "-i"]).arg(path).args(["-f", "rawvideo", "-pix_fmt", "rgb24", "-"]).output().unwrap().stdout;
        assert_eq!(raw.len(), 1280 * 720 * 3, "{}", path.display());
        let i = (360 * 1280 + 640) * 3;
        (1280, 720, [raw[i], raw[i + 1], raw[i + 2]])
    };
    for name in ["thumb.jpg", "thumb.PNG"] {
        let out = dir.join(name);
        let written = write(s.project(), &out).unwrap();
        assert!(!written.large && written.bytes as u64 == std::fs::metadata(&out).unwrap().len());
        let (_, _, [r, g, b]) = middle(&out);
        assert!(r < 40 && g < 40 && b > 200, "{name}: {r} {g} {b}");
    }
    let png = std::fs::read(dir.join("thumb.PNG")).unwrap();
    assert_eq!(&png[1..4], b"PNG");
    // The source is safe, and there has to be something to write.
    assert!(write(s.project(), &source).is_err());
    s.edit(&Edit::MakeThumbnail { name: None, at: None, media: None, like: None }).unwrap();
    assert!(write(s.project(), &dir.join("empty.jpg")).is_err());
    assert!(!dir.join("empty.jpg").exists());
    // Small ones, blank or not.
    let small = montague_lib::thumbnail::draw(s.project(), 168).unwrap();
    assert_eq!((small.width(), small.height()), (168, 94));
    assert!(!stills::image(&small, stills::ImageKind::Jpeg { quality: 3 }).unwrap().is_empty());
}
