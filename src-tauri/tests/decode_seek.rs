//! Seek-accuracy tests for the preview decoder. Clips are generated with the
//! `ffmpeg` CLI; the tests are skipped when it isn't installed.

use std::path::{Path, PathBuf};
use std::process::Command;

use montague_lib::preview::decode::{self, Media, SeekResult};

const FPS: f64 = 30.0;
const FRAME: f64 = 1.0 / FPS;

fn ffmpeg_available() -> bool {
    Command::new("ffmpeg").arg("-version").output().is_ok_and(|o| o.status.success())
}

/// A 4 s, 30 fps, long-GOP H.264 clip (keyframe every 2 s, with B-frames).
/// `offset` shifts the container timestamps so the stream starts late.
fn make_clip(name: &str, offset: f64) -> PathBuf {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("montague-decode-tests");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi"])
        .args(["-i", "testsrc=size=320x240:rate=30", "-t", "4"])
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-g", "60", "-bf", "2", "-pix_fmt", "yuv420p"])
        .args(["-output_ts_offset", &offset.to_string()])
        .arg(&path)
        .status()
        .expect("run ffmpeg");
    assert!(status.success(), "ffmpeg failed to make {name}");
    path
}

fn open(path: &Path) -> Media {
    decode::init().unwrap();
    Media::open(path).expect("open clip").0
}

fn exact_time(media: &mut Media, t: f64) -> f64 {
    match media.seek(t).expect("seek") {
        SeekResult::Exact(d) => d.time,
        SeekResult::Approximate(_) => panic!("uncancelled seek returned an approximate frame"),
        SeekResult::Nothing => panic!("seek to {t} returned nothing"),
    }
}

/// The frame on screen at `t` starts at the frame boundary at or before it.
fn expected_frame(t: f64) -> f64 {
    ((t + 1e-6) / FRAME).floor() * FRAME
}

fn assert_frame(actual: f64, t: f64) {
    let want = expected_frame(t);
    assert!(
        (actual - want).abs() < FRAME / 4.0,
        "seek to {t:.4}: got frame at {actual:.4}, want {want:.4}"
    );
}

fn check_seeks(path: &Path) {
    let mut media = open(path);
    assert!((media.duration - 4.0).abs() < 0.1, "duration {}", media.duration);

    // Random access, forward and backward across GOP boundaries.
    for t in [0.0, 1.5, 3.2, 0.7, 2.05, 1.99, 3.9] {
        assert_frame(exact_time(&mut media, t), t);
    }
    // Frame stepping both ways.
    for i in 0..10 {
        let t = 2.5 + i as f64 * FRAME;
        assert_frame(exact_time(&mut media, t), t);
    }
    for i in 0..10 {
        let t = 2.5 - i as f64 * FRAME;
        assert_frame(exact_time(&mut media, t), t);
    }
}

#[test]
fn seeks_land_on_the_right_frame() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    check_seeks(&make_clip("zero-start.mp4", 0.0));
}

#[test]
fn timeline_starts_at_zero_when_the_stream_starts_late() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let path = make_clip("late-start.mp4", 10.0);
    let mut media = open(&path);
    let first = media.next_frame().unwrap().expect("first frame");
    assert!(first.time.abs() < FRAME / 4.0, "first frame at {}", first.time);
    check_seeks(&path);
}

#[test]
fn seeking_between_frames_does_not_skip_the_next_one() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let mut media = open(&make_clip("lookahead.mp4", 0.0));
    // Mid-frame target: shows frame 30 and must keep frame 31 for playback.
    let t = 30.5 * FRAME;
    assert_frame(exact_time(&mut media, t), t);
    let next = media.next_frame().unwrap().expect("next frame");
    assert!((next.time - 31.0 * FRAME).abs() < FRAME / 4.0, "next frame at {}", next.time);
}

#[test]
fn cancelled_seek_returns_an_approximate_frame() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let mut media = open(&make_clip("cancel.mp4", 0.0));
    // Target late in a GOP so reaching it takes many decoded frames.
    let (result, decoded) = media.seek_cancellable(1.9, &|| true, &mut |_| {}).unwrap();
    match result {
        SeekResult::Approximate(d) => assert!(d.time < 1.9, "approximate frame at {}", d.time),
        _ => panic!("expected an approximate frame"),
    }
    assert_eq!(decoded, 1, "should stop after the first decoded frame");
    // The next exact seek still lands correctly.
    assert_frame(exact_time(&mut media, 1.9), 1.9);
}

#[test]
fn seeking_into_a_vfr_gap_retries_from_a_keyframe() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let source = make_clip("vfr-source.mp4", 0.0);
    let path = source.with_file_name("vfr-gap.mp4");
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(source)
        .args(["-vf", "select=not(between(n\\,30\\,59))", "-fps_mode", "vfr"])
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-g", "120"])
        .arg(&path)
        .status()
        .unwrap();
    assert!(status.success());
    let mut media = open(&path);
    // Consume the frame before the gap. The next frame begins at 2 s,
    // despite the stream's much shorter nominal frame duration.
    for _ in 0..30 {
        media.next_frame().unwrap().expect("frame before gap");
    }
    let actual = exact_time(&mut media, 1.1);
    assert!((actual - 29.0 * FRAME).abs() < 1e-4, "frame at {actual}");
    let next = media.next_frame().unwrap().expect("frame after gap");
    assert!((next.time - 2.0).abs() < 1e-4);
}
