//! Subjects cut out of pictures, from the file to what is drawn.

#[cfg(target_os = "macos")]
mod common;

use std::path::PathBuf;

use montague_lib::project::session::{Edit, PlacementChange, Probe, Session};
use montague_lib::project::{ClipId, Color, CutOut, Project, Time, TitleChange, TitleStyle};

fn video(path: &str) -> Probe {
    Probe { path: PathBuf::from(path), duration: Time::from_secs_f64(10.0), has_video: true, has_audio: true, width: 1280, height: 720, fps: 30.0, still: false, aspect: 16.0 / 9.0 }
}

fn thumbnail() -> (Session, ClipId) {
    let mut s = Session::default();
    s.import(&[video("/media/talk.mp4")]).unwrap();
    s.edit(&Edit::MakeThumbnail { name: None, at: Some(2.0), media: None, like: None }).unwrap();
    let clip = s.project().tracks[0].clips[0].id;
    (s, clip)
}

fn cut(clip: ClipId, on: bool, outline: Option<f64>) -> Edit {
    Edit::CutOut { clips: vec![clip], on, outline, color: None }
}

fn words(s: &mut Session) -> ClipId {
    let title = Box::new(TitleChange { text: Some("WORDS".into()), size: Some(0.3), ..TitleChange::default() });
    s.edit(&Edit::AddTitle { at: 2.5, length: None, style: TitleStyle::Title, title, change: PlacementChange::default() }).unwrap();
    s.project().tracks.iter().flat_map(|t| &t.clips).find(|c| c.title.is_some()).unwrap().id
}

fn order(p: &Project) -> Vec<ClipId> {
    p.validate().unwrap();
    p.tracks.iter().flat_map(|t| &t.clips).map(|c| c.id).collect()
}

#[test]
fn a_subject_goes_in_front_of_the_words() {
    let (mut s, held) = thumbnail();
    let words = words(&mut s);
    s.edit(&Edit::InFront { clip: held }).unwrap();
    let front = order(s.project())[0];
    assert_eq!(order(s.project()), [front, words, held]);
    let clip = |s: &Session, id| s.project().clip(id).unwrap().1.clone();
    assert_eq!((clip(&s, front).cut_out, clip(&s, held).cut_out), (Some(CutOut::default()), None));

    // Another frame is another for both.
    s.edit(&Edit::PickFrame { clip: held, at: 4.0 }).unwrap();
    assert_eq!(clip(&s, front).source_in, clip(&s, held).source_in);
    s.edit(&Edit::PickFrame { clip: front, at: 5.0 }).unwrap();
    assert!((clip(&s, held).source_in.as_secs_f64() - 5.0).abs() < 1e-6);
    s.undo().unwrap();
    assert!((clip(&s, held).source_in.as_secs_f64() - 4.0).abs() < 1e-6, "in one step");

    // Already cut out, it is only moved.
    s.edit(&Edit::MoveTrack { track: s.project().tracks[0].id, index: 2 }).unwrap();
    s.edit(&Edit::InFront { clip: front }).unwrap();
    assert_eq!(order(s.project()), [front, words, held]);
    // Variants keep it.
    s.edit(&Edit::MakeThumbnail { name: None, at: None, media: None, like: s.project().on }).unwrap();
    assert_eq!(s.project().tracks[0].clips[0].cut_out, Some(CutOut::default()));
}

#[test]
fn only_what_holds_still_is_cut_out() {
    let (mut s, held) = thumbnail();
    let words = words(&mut s);
    assert!(s.edit(&cut(words, true, None)).is_err());
    s.edit(&cut(held, true, Some(9.0))).unwrap();
    let how = |s: &Session| s.project().clip(held).unwrap().1.cut_out;
    assert_eq!(how(&s).unwrap().outline, CutOut::WIDEST);
    s.edit(&Edit::CutOut { clips: vec![held], on: true, outline: None, color: Some(Color::BLACK) }).unwrap();
    assert_eq!(how(&s), Some(CutOut { outline: CutOut::WIDEST, color: Color::BLACK }));
    assert!(s.edit(&cut(held, true, Some(f64::NAN))).is_err());
    s.edit(&cut(held, false, None)).unwrap();
    assert_eq!(how(&s), None);

    s.open_timeline(None).unwrap();
    let playing = s.project().tracks[0].clips[0].id;
    assert!(s.edit(&cut(playing, true, None)).is_err(), "it moves");
    assert!(s.edit(&Edit::InFront { clip: playing }).is_err());
    s.edit(&Edit::Freeze { at: 3.0, length: None, clip: None }).unwrap();
    let frozen = s.project().tracks.iter().flat_map(|t| &t.clips).find(|c| c.speed.frozen()).unwrap().id;
    s.edit(&cut(frozen, true, None)).unwrap();
    assert!(s.project().cut_out(s.project().clip(frozen).unwrap().1).is_some());
}

/// Uses the system's own finder.
#[cfg(target_os = "macos")]
#[test]
fn the_person_is_drawn_without_the_background() {
    use montague_lib::preview::{cutout, decode};
    use std::path::Path;

    if !common::ffmpeg_available() {
        return;
    }
    decode::init().unwrap();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("montague-cutout-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // The drawn person, 720 of 1280 across, and then nobody.
    let path = dir.join("talk.mp4");
    let made = std::process::Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y", "-loop", "1", "-t", "2", "-r", "25", "-i", concat!(env!("CARGO_MANIFEST_DIR"), "/tests/pictures/face.jpg")])
        .args(["-f", "lavfi", "-i", "color=0x54606b:size=1280x720:rate=25:duration=4"])
        .args(["-filter_complex", "[0:v]scale=720:720[f];[1:v][f]overlay=x=280:y=0:eof_action=pass,format=yuv420p", "-c:v", "libx264", "-preset", "ultrafast"])
        .arg(&path)
        .status()
        .unwrap();
    assert!(made.success());
    let mut s = Session::default();
    s.import(&[decode::probe(&path).unwrap()]).unwrap();
    s.edit(&Edit::MakeThumbnail { name: None, at: Some(1.0), media: None, like: None }).unwrap();
    let clip = s.project().tracks[0].clips[0].id;
    let finds = |s: &Session| cutout::finds(s.project(), s.project().clip(clip).unwrap().1, &|p| p.into()).unwrap();
    assert!(finds(&s));

    // B, G, R at a place of 1280 by 720.
    let at = |s: &Session, places: &[(usize, usize)]| -> Vec<[u8; 3]> {
        let drawn = montague_lib::thumbnail::draw(s.project(), 1280).unwrap();
        if let Ok(to) = std::env::var("CUT_OUT_SHOTS") {
            std::fs::create_dir_all(&to).unwrap();
            let n = std::fs::read_dir(&to).unwrap().count();
            montague_lib::thumbnail::write(s.project(), &Path::new(&to).join(format!("{n}.png"))).unwrap();
        }
        places.iter().map(|(x, y)| drawn.data(0)[y * drawn.stride(0) + x * 4..][..3].try_into().unwrap()).collect()
    };
    let (skin, wall, above_head) = ((640, 380), (100, 100), (640, 40));
    let whole = at(&s, &[skin, wall]);
    s.edit(&cut(clip, true, None)).unwrap();
    let alone = at(&s, &[skin, wall, above_head]);
    assert_eq!((alone[0], alone[1], alone[2]), (whole[0], [0; 3], [0; 3]), "the person, over nothing");
    // The line is just outside them.
    s.edit(&Edit::CutOut { clips: vec![clip], on: true, outline: Some(0.05), color: Some(Color::new(255, 0, 0, 255)) }).unwrap();
    let lined = at(&s, &[skin, wall, (640, 55), (640, 20)]);
    assert_eq!((lined[0], lined[1], lined[3]), (whole[0], [0; 3], [0; 3]));
    assert!(lined[2][2] > 240 && lined[2][0] < 15 && lined[2][1] < 15, "{lined:?}");

    // Words over the picture are behind the person once they're in front.
    s.edit(&cut(clip, false, None)).unwrap();
    words(&mut s);
    let white = |s: &Session, x: std::ops::Range<usize>| {
        let places: Vec<_> = (250..470).flat_map(|y| x.clone().step_by(3).map(move |x| (x, y))).collect();
        at(s, &places).iter().filter(|c| c.iter().all(|v| *v > 240)).count()
    };
    assert!(white(&s, 520..760) > 500, "over the face");
    let beside = white(&s, 0..400);
    s.edit(&Edit::InFront { clip }).unwrap();
    assert_eq!(white(&s, 520..760), 0, "behind the face");
    assert!(beside > 100 && white(&s, 0..400) == beside, "and still beside it");

    // With nobody there, there is nothing to cut out, nor to draw in front.
    s.edit(&Edit::PickFrame { clip, at: 3.0 }).unwrap();
    assert!(!finds(&s));
    assert!(white(&s, 520..760) > 500);
    let _ = std::fs::remove_dir_all(&dir);
}
