//! A face found in footage and followed, from the file to the framing. Only
//! on a Mac, whose own face finder it uses.
#![cfg(target_os = "macos")]

mod common;

use std::path::Path;
use std::process::Command;

use montague_lib::follow::plan;
use montague_lib::index::faces;
use montague_lib::preview::decode;
use montague_lib::project::keys::Prop;
use montague_lib::project::session::{Edit, Session};
use montague_lib::project::Time;

#[test]
fn a_drawn_face_that_crosses_the_picture_is_followed() {
    if !common::ffmpeg_available() {
        return;
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("montague-follow-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("talk.mp4");
    // The left edge of the face's picture, 300 of 1280 across: it moves for
    // two seconds, and after a cut at six it is back on the left.
    let left = |t: f64| if t < 6.0 { 60.0 + 760.0 * ((t - 2.0) / 2.0).clamp(0.0, 1.0) } else { 160.0 };
    let face = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/pictures/face.jpg");
    let made = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "color=0x54606b:size=1280x720:rate=25:duration=6"])
        .args(["-f", "lavfi", "-i", "color=0xd8c8a0:size=1280x720:rate=25:duration=3", "-i", face])
        .args(["-filter_complex", "[2:v]split[a][b];[0:v][a]overlay=x='60+760*clip((t-2)/2,0,1)':y=220[c];[1:v][b]overlay=x=160:y=220[d];[c][d]concat=n=2:v=1:a=0,format=yuv420p[v]", "-map", "[v]"])
        .args(["-c:v", "libx264", "-preset", "ultrafast"])
        .arg(&path)
        .status()
        .unwrap();
    assert!(made.success());

    let watched = faces::watch(&path, 1.0..8.0, &mut |_| true).unwrap().unwrap();
    assert_eq!(watched.cuts.len(), 1, "{:?}", watched.cuts);
    assert!((watched.cuts[0] - 6.0).abs() < 0.01);
    let seen = watched.speaker();
    assert!(seen.len() > 30, "it is found: {seen:?}");
    for (t, x, _) in &seen {
        assert!((x * 1280.0 - left(*t) - 150.0).abs() < 40.0, "at {t}: {x}");
    }
    assert_eq!(faces::watch(&path, 1.0..8.0, &mut |_| false).unwrap(), None, "it can be stopped");

    let mut s = Session::default();
    s.import(&[decode::probe(&path).unwrap()]).unwrap();
    s.edit(&Edit::MakeShort { ranges: vec![(1.0, 8.0)], name: None }).unwrap();
    let clip = s.project().tracks[0].clips[0].id;
    let mut done = 0.0;
    let (edit, without) = plan(s.project(), &[clip], &|p| p.into(), &mut |d| {
        assert!((done..=1.0).contains(&d));
        done = d;
        true
    })
    .unwrap()
    .unwrap();
    assert!(without.is_empty());
    s.edit(&edit).unwrap();
    let clip = s.project().clip(clip).unwrap().1;
    assert!(clip.keys.of(Prop::X).len() <= 5, "{:?}", clip.keys);
    let shown = 81.0 / 256.0;
    for k in 0..175 {
        let t = f64::from(k) / 25.0;
        let middle = 0.5 - clip.posed(Time::from_secs_f64(t)).placement.x * shown;
        let face = (left(t + 1.0) + 150.0) / 1280.0;
        assert!((middle - face).abs() < 0.4 * shown, "at {t}: shows {middle}, the face is at {face}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
