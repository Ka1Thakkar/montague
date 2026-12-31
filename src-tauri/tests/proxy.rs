//! Headless tests of proxies: same frame times as the original, every frame a
//! keyframe, at most 540 tall, and the worker reports and finds them.
//! Footage is generated with the `ffmpeg` CLI; the tests are skipped when it
//! isn't installed.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, OnceLock};
use std::sync::mpsc;
use std::time::Duration;

use ffmpeg_next as ffmpeg;
use montague_lib::preview::decode::{self, Media};
use montague_lib::preview::timeline_video::{MediaPaths, Shown, TimelineVideo};
use montague_lib::project::{Clip, ClipId, Op, Project, Time, TrackKind, edit};
use montague_lib::proxy::{self, Proxies, ProxyError, Status};

fn ffmpeg_available() -> bool {
    Command::new("ffmpeg").arg("-version").output().is_ok_and(|o| o.status.success())
}

fn dir() -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("montague-proxy-tests-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn generate(name: &str, size: &str, rate: &str, secs: &str) -> PathBuf {
    let path = dir().join(name);
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(["-f", "lavfi", "-i", &format!("testsrc=size={size}:rate={rate}"), "-t", secs])
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-g", "250", "-bf", "2", "-pix_fmt", "yuv420p"])
        .arg(&path)
        .status()
        .expect("run ffmpeg");
    assert!(status.success());
    path
}

/// 2 s of 1280×720 at 25 fps with a long GOP and B-frames.
fn large() -> PathBuf {
    static CLIP: OnceLock<PathBuf> = OnceLock::new();
    CLIP.get_or_init(|| generate("large.mp4", "1280x720", "25", "2")).clone()
}

fn times(path: &Path) -> Vec<f64> {
    let (mut media, _) = Media::open(path).unwrap();
    let mut out = Vec::new();
    while let Some(d) = media.next_frame().unwrap() {
        out.push(d.time);
    }
    out
}

#[test]
fn a_proxy_keeps_the_frame_times_and_is_all_keyframes() {
    if !ffmpeg_available() {
        return;
    }
    decode::init().unwrap();
    let original = large();
    let out = dir().join("large-proxy.mp4");
    let mut fractions = Vec::new();
    proxy::make(&original, &out, &mut |f| {
        fractions.push(f);
        true
    })
    .unwrap();
    assert!(!out.with_extension("mp4.part").exists());
    assert!(fractions.windows(2).all(|w| w[0] <= w[1]) && fractions.last().is_some_and(|f| *f > 0.9));

    let (_, info) = Media::open(&out).unwrap();
    assert_eq!((info.width, info.height), (960, 540));

    let (a, b) = (times(&original), times(&out));
    assert_eq!(a.len(), 50);
    assert_eq!(a.len(), b.len());
    for (x, y) in a.iter().zip(&b) {
        assert!((x - y).abs() < 1e-3, "{x} vs {y}");
    }

    let mut input = ffmpeg::format::input(&out).unwrap();
    let mut packets = 0;
    for (_, packet) in input.packets() {
        assert!(packet.is_key());
        packets += 1;
    }
    assert_eq!(packets, 50);
}

#[test]
fn a_cancelled_proxy_leaves_nothing_behind() {
    if !ffmpeg_available() {
        return;
    }
    let out = dir().join("cancelled-proxy.mp4");
    let mut calls = 0;
    let result = proxy::make(&large(), &out, &mut |_| {
        calls += 1;
        calls < 10
    });
    assert!(matches!(result, Err(ProxyError::Cancelled)));
    assert!(!out.exists() && !out.with_extension("mp4.part").exists());
}

#[test]
fn the_worker_builds_what_is_asked_and_skips_small_files() {
    if !ffmpeg_available() {
        return;
    }
    let small = generate("small.mp4", "320x240", "30", "1");
    let cache = dir().join("cache");
    let (tx, rx) = mpsc::channel();
    let proxies = Proxies::start(cache.clone(), move |e| tx.send(e).unwrap());
    proxies.request(&large());
    proxies.request(&small);
    proxies.request(&large()); // already queued: ignored

    let mut done = Vec::new();
    while done.len() < 2 {
        let e = rx.recv_timeout(Duration::from_secs(60)).expect("an event");
        if matches!(e.status, Status::Ready | Status::NotNeeded | Status::Failed { .. }) {
            done.push(e);
        }
    }
    assert_eq!(done[0].original, large());
    assert_eq!(done[0].status, Status::Ready);
    assert_eq!(done[1].original, small);
    assert_eq!(done[1].status, Status::NotNeeded);

    let found = proxies.lookup(&large()).expect("the proxy");
    assert!(found.starts_with(&cache) && found.exists());
    assert_eq!(proxies.lookup(&small), None);
    proxies.stop();

    // A new worker finds the proxy on disk without building it again.
    let (tx, rx) = mpsc::channel();
    let again = Proxies::start(cache, move |e| tx.send(e).unwrap());
    again.request(&large());
    let statuses: Vec<_> = std::iter::from_fn(|| rx.recv_timeout(Duration::from_secs(10)).ok())
        .take_while(|e| !matches!(e.status, Status::Ready))
        .map(|e| e.status)
        .collect();
    assert_eq!(statuses, vec![Status::Queued]);
    assert_eq!(again.lookup(&large()), Some(found));
    again.stop();
}

#[test]
fn the_timeline_shows_the_proxy_with_the_original_timing() {
    if !ffmpeg_available() {
        return;
    }
    decode::init().unwrap();
    let original = large();
    let proxy_path = dir().join("timeline-proxy.mp4");
    proxy::make(&original, &proxy_path, &mut |_| true).unwrap();

    // One clip: 0.5 s of media from 1 s in.
    let mut p = Project::default();
    let op = edit::add_media(&p, original.clone(), Time::from_secs_f64(2.0), true, false);
    let Op::AddMedia { media: ref m } = op else { unreachable!() };
    let media = m.id;
    p.apply(op).unwrap();
    let op = edit::add_track(&p, TrackKind::Video, "V1", 0);
    let Op::AddTrack { track: ref t, .. } = op else { unreachable!() };
    let track = t.id;
    p.apply(op).unwrap();
    let clip = Clip {
        id: ClipId(p.new_id()),
        media,
        start: Time::ZERO,
        source_in: Time::from_secs_f64(1.0),
        duration: Time::from_secs_f64(0.5),
        sound: false,
        level: Default::default(),
        placement: Default::default(),
        grade: Default::default(),
        cut_out: None,
        zooms: Vec::new(),
        mount: None,
        cursor: Default::default(),
        title: None,
        card: None,
        scene: None,
        enter: None,
        exit: None,
        speed: Default::default(),
        keys: Default::default(),
        spoken: None,
        cue: None,
    };
    p.apply(Op::AddClip { track, clip }).unwrap();
    let project = Arc::new(p);

    let at = |shown: &Shown| {
        let frame = shown.picture.top().unwrap();
        (frame.planes[0].width, frame.pts)
    };
    let frames = |video: &mut TimelineVideo| -> Vec<(u32, f64)> {
        let first = video.seek(0.0, &|| false).unwrap().unwrap();
        let mut out = vec![at(&first)];
        while let Some(shown) = video.next(None).unwrap() {
            out.push(at(&shown));
        }
        out
    };
    let originals = frames(&mut TimelineVideo::new(project.clone()));
    let wanted = original.clone();
    let paths: MediaPaths = Arc::new(move |p: &Path| (p == wanted).then(|| proxy_path.clone()));
    let mut with_proxy = TimelineVideo::reusing(project.clone(), None, Some(paths));
    let proxied = frames(&mut with_proxy);

    assert!(originals.len() >= 12);
    assert_eq!(originals.len(), proxied.len());
    for ((w0, t0), (w1, t1)) in originals.iter().zip(&proxied) {
        assert_eq!((*w0, *w1), (1280, 960));
        assert!((t0 - t1).abs() < 1e-3, "{t0} vs {t1}");
    }

    // Turning proxies off reopens the original.
    let mut back = TimelineVideo::reusing(project, Some(with_proxy), None);
    assert_eq!(at(&back.seek(0.25, &|| false).unwrap().unwrap()).0, 1280);
}

/// How the preview would show `path`'s first frame: its colour matrix (0 is
/// BT.709) and display aspect.
fn shown(path: &Path) -> (u32, f64) {
    let (mut source, _) = montague_lib::preview::frames::FrameSource::open(path).unwrap();
    let frame = source.seek(0.0).unwrap().unwrap().frame;
    (frame.matrix, frame.display_aspect)
}

#[test]
fn a_proxy_shows_the_colours_and_shape_of_the_original() {
    if !ffmpeg_available() {
        return;
    }
    decode::init().unwrap();
    // Untagged HD is read as BT.709; its 540-line proxy must say so rather
    // than be guessed BT.601 from its size.
    let hd = large();
    let out = dir().join("hd-proxy.mp4");
    proxy::make(&hd, &out, &mut |_| true).unwrap();
    assert_eq!(shown(&hd).0, 0);
    assert_eq!(shown(&out), shown(&hd));

    // Anamorphic: 1440×1080 pixels shown 16:9.
    let wide = dir().join("anamorphic.mp4");
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(["-f", "lavfi", "-i", "testsrc=size=1440x1080:rate=25", "-t", "0.4"])
        .args(["-vf", "setsar=4/3", "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p"])
        .arg(&wide)
        .status()
        .expect("run ffmpeg");
    assert!(status.success());
    let out = dir().join("anamorphic-proxy.mp4");
    proxy::make(&wide, &out, &mut |_| true).unwrap();
    let (matrix, aspect) = shown(&out);
    assert!((shown(&wide).1 - 16.0 / 9.0).abs() < 0.01);
    assert!((aspect - 16.0 / 9.0).abs() < 0.01, "{aspect}");
    assert_eq!(matrix, 0);
}

#[test]
fn the_timeline_gets_small_pictures_of_the_right_frames() {
    if !ffmpeg_available() {
        return;
    }
    use montague_lib::clip_art::{HEIGHT, Pictures};
    let pictures = Pictures::default();
    let size = |jpeg: &[u8], name: &str| {
        let file = dir().join(name);
        std::fs::write(&file, jpeg).unwrap();
        let (_, info) = Media::open(&file).unwrap();
        (info.width, info.height)
    };
    let small = generate("pictures.mp4", "320x180", "25", "2");
    let first = pictures.at(&small, 0.0, HEIGHT).unwrap();
    assert_eq!(size(&first, "picture.jpg"), (206, 116));
    // Within one frame it's the same picture, and later another; past the
    // end, the last one.
    let later = pictures.at(&small, 1.0, HEIGHT).unwrap();
    assert_eq!(later, pictures.at(&small, 1.02, HEIGHT).unwrap());
    assert_ne!(later, first);
    assert_eq!(pictures.at(&small, 1.97, HEIGHT).unwrap(), pictures.at(&small, 9.0, HEIGHT).unwrap());
    // Back again, after other files took its place.
    for i in 0..4 {
        pictures.at(&generate(&format!("other{i}.mp4"), "320x180", "25", "1"), 0.5, HEIGHT).unwrap();
    }
    assert_eq!(pictures.at(&small, 0.0, HEIGHT).unwrap(), first);
    assert!(pictures.at(Path::new("/nowhere.mp4"), 0.0, HEIGHT).is_err());
}
