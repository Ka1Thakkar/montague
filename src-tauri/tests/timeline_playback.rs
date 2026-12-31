//! Headless tests that the preview plays a timeline: the right media frame at
//! every timeline frame across cuts, gaps and stacked tracks, and the right
//! sound mixed from clips. Clips are generated with the `ffmpeg` CLI; the
//! tests are skipped when it isn't installed.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, OnceLock};

use montague_lib::preview::audio::AudioSource;
use montague_lib::preview::{Picture, Trying, decode};
use montague_lib::preview::timeline_audio::TimelineAudio;
use montague_lib::preview::timeline_video::TimelineVideo;
use montague_lib::project::{Clip, ClipId, Ease, Key, Keys, MediaId, Op, Placement, Project, Rate, Settings, Speed, Time, TrackId, TrackKind, Transition, TransitionKind, edit};

const FRAME: f64 = 1.0 / 30.0;
/// Where the tone starts in the generated clip's audio.
const ONSET: f64 = 2.0;
const RATE: u32 = 48_000;

fn ffmpeg_available() -> bool {
    Command::new("ffmpeg").arg("-version").output().is_ok_and(|o| o.status.success())
}

/// 4 s, 30 fps, long GOP, with AAC audio silent until [`ONSET`] then a tone.
/// Made once per test process (tests run in parallel and share it), in a
/// directory of its own so concurrent runs don't overwrite each other.
fn make_clip() -> PathBuf {
    static CLIP: OnceLock<PathBuf> = OnceLock::new();
    CLIP.get_or_init(generate_clip).clone()
}

fn generate_clip() -> PathBuf {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("montague-timeline-tests-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("source.mp4");
    let tone = format!("aevalsrc=if(gte(t\\,{ONSET})\\,0.8*sin(2*PI*440*t)\\,0):s=48000");
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(["-f", "lavfi", "-i", "testsrc=size=320x240:rate=30"])
        .args(["-f", "lavfi", "-i", &tone, "-t", "4"])
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-g", "60", "-bf", "2", "-pix_fmt", "yuv420p"])
        .args(["-c:a", "aac"])
        .arg(&path)
        .status()
        .expect("run ffmpeg");
    assert!(status.success());
    path
}

fn secs(s: f64) -> Time {
    Time::from_secs_f64(s)
}

struct Fixture {
    project: Project,
    media: MediaId,
    tracks: Vec<TrackId>,
}

/// A project at 30 fps with the clip as media and the given tracks, top
/// first.
fn fixture(path: &Path, kinds: &[TrackKind]) -> Fixture {
    decode::init().unwrap();
    let (_, info) = decode::Media::open(path).unwrap();
    let mut project = Project::default();
    let settings = Settings { width: 320, height: 240, rate: Rate { num: 30, den: 1 }, ..Settings::default() };
    project.apply(Op::SetSettings { settings }).unwrap();
    let op = edit::add_media(&project, path.to_path_buf(), secs(info.duration), true, true);
    let Op::AddMedia { media: ref m } = op else { unreachable!() };
    let media = m.id;
    project.apply(op).unwrap();
    let mut tracks = Vec::new();
    for (i, &kind) in kinds.iter().enumerate() {
        let op = edit::add_track(&project, kind, format!("T{i}"), i);
        let Op::AddTrack { track: ref t, .. } = op else { unreachable!() };
        tracks.push(t.id);
        project.apply(op).unwrap();
    }
    Fixture { project, media, tracks }
}

impl Fixture {
    fn clip(&mut self, track: usize, start: f64, source_in: f64, duration: f64, sound: bool) -> ClipId {
        let id = ClipId(self.project.new_id());
        let clip = Clip {
            id,
            media: self.media,
            start: secs(start),
            source_in: secs(source_in),
            duration: secs(duration),
            sound,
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
        self.project.apply(Op::AddClip { track: self.tracks[track], clip }).unwrap();
        id
    }
}

/// The media time the viewer should see at timeline frame `index`, or `None`
/// for black: the top video clip covering it, frame-on-screen style.
fn expected_source(project: &Project, index: i64) -> Option<f64> {
    let t = Time::from_frames(index, project.settings.rate);
    let clip = project.tracks.iter().filter(|t| t.kind == TrackKind::Video).find_map(|tr| tr.clip_at(t))?;
    let source = (clip.source_in + (t - clip.start)).as_secs_f64();
    Some(((source + 1e-6) / FRAME).floor() * FRAME)
}

fn check_frame(project: &Project, index: i64, picture: &Picture, how: &str) {
    match expected_source(project, index) {
        None => assert!(picture.layers.is_empty(), "{how}: frame {index} should be black"),
        Some(want) => {
            assert_eq!(picture.layers.len(), 1, "{how}: frame {index}, want only media {want:.4}");
            let frame = picture.top().unwrap();
            assert!((frame.pts - want).abs() < FRAME / 4.0, "{how}: frame {index} shows {:.4}, want {want:.4}", frame.pts);
        }
    }
}

/// Cuts between non-contiguous source ranges, a gap, and a clip on a higher
/// track covering part of another.
fn edited(path: &Path) -> Fixture {
    let mut f = fixture(path, &[TrackKind::Video, TrackKind::Video, TrackKind::Audio]);
    f.clip(1, 0.0, 1.0, 1.0, true); // 0–1 s shows media 1–2 s
    f.clip(1, 1.0, 3.0, 0.5, true); // 1–1.5 s shows media 3–3.5 s (backward-free jump)
    f.clip(1, 2.0, 0.5, 0.5, true); // gap 1.5–2 s, then media 0.5–1 s (jump back)
    f.clip(0, 0.4, 2.5, 0.2, true); // top track covers 0.4–0.6 s with media 2.5 s
    f
}

#[test]
fn playback_shows_the_right_frame_across_cuts_gaps_and_tracks() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let f = edited(&make_clip());
    let project = Arc::new(f.project);
    let mut video = TimelineVideo::new(project.clone());
    let first = video.seek(0.0, &|| false).unwrap().unwrap();
    check_frame(&project, 0, &first.picture, "seek");
    let mut index = 0;
    while let Some(shown) = video.next(None).unwrap() {
        index += 1;
        assert!((shown.time - index as f64 * FRAME).abs() < 1e-9, "timeline time of frame {index}");
        check_frame(&project, index, &shown.picture, "playback");
    }
    assert_eq!(index, 74, "2.5 s at 30 fps is frames 0–74");
}

#[test]
fn cuts_are_prepared_ahead_and_show_the_right_frame() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let f = edited(&make_clip());
    let project = Arc::new(f.project);
    let mut video = TimelineVideo::new(project.clone());
    video.seek(0.0, &|| false).unwrap();
    let mut index = 0;
    let mut prepared = Vec::new();
    while let Some(shown) = video.next(None).unwrap() {
        index += 1;
        check_frame(&project, index, &shown.picture, "playback with preparation");
        if shown.prepared {
            prepared.push(index);
        }
        // Real playback leaves a frame's time between frames; this leaves
        // the preparer enough of it even on a busy machine.
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    // Clips come on screen at frames 12, 18, 30 and 60 (45 is the gap).
    assert!(prepared.iter().all(|i| [12, 18, 30, 60].contains(i)), "prepared at {prepared:?}");
    assert!(prepared.len() >= 3, "only {prepared:?} of the four cuts were prepared in time");
}

#[test]
fn seeking_anywhere_shows_the_right_frame() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let f = edited(&make_clip());
    let project = Arc::new(f.project);
    let mut video = TimelineVideo::new(project.clone());
    // Forward and backward, into cuts, gaps and the top track.
    for index in [0, 12, 13, 17, 18, 40, 29, 30, 44, 45, 50, 59, 60, 74, 3, 70, 31] {
        let t = index as f64 * FRAME + FRAME / 3.0;
        let shown = video.seek(t, &|| false).unwrap().unwrap();
        check_frame(&project, index, &shown.picture, &format!("seek to {t:.4}"));
        // Playing on from a seek continues correctly.
        if let Some(next) = video.next(None).unwrap() {
            check_frame(&project, index + 1, &next.picture, "after seek");
        }
    }
}

#[test]
fn dropping_frames_catches_up_with_the_clock() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let f = edited(&make_clip());
    let project = Arc::new(f.project);
    let mut video = TimelineVideo::new(project.clone());
    video.seek(0.0, &|| false).unwrap();
    let shown = video.next(Some(1.2)).unwrap().unwrap();
    assert!((shown.time - 36.0 * FRAME).abs() < 1e-9, "jumped to {}", shown.time);
    check_frame(&project, 36, &shown.picture, "after drop");
}

/// The whole mix, read from `from` seconds, as mono-ish peaks per 10 ms.
fn read_all(audio: &mut TimelineAudio) -> Vec<f32> {
    let mut out = Vec::new();
    while audio.read(&mut out).unwrap() {}
    out
}

/// Peak level in output time window `[a, b)` (stereo).
fn peak(samples: &[f32], a: f64, b: f64) -> f32 {
    let (i, j) = ((a * f64::from(RATE)) as usize * 2, (b * f64::from(RATE)) as usize * 2);
    samples[i.min(samples.len())..j.min(samples.len())].iter().fold(0.0, |m, s| m.max(s.abs()))
}

#[test]
fn sound_follows_the_cuts() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let mut f = fixture(&make_clip(), &[TrackKind::Video, TrackKind::Audio]);
    f.clip(0, 0.0, 1.5, 1.0, true); // tone from 0.5 s (media 2.0 s)
    f.clip(0, 3.0, 2.0, 0.5, true); // gap 1–3 s, then tone straight away
    let mut audio = TimelineAudio::new(Arc::new(f.project), RATE, 2);
    let mix = read_all(&mut audio);
    assert_eq!(mix.len(), (3.5 * f64::from(RATE)) as usize * 2, "length of the timeline");
    assert!(peak(&mix, 0.0, 0.49) < 0.05, "silent before the tone");
    assert!(peak(&mix, 0.52, 0.98) > 0.4, "tone at 0.5 s");
    assert_eq!(peak(&mix, 1.0, 3.0), 0.0, "the gap is silent");
    assert!(peak(&mix, 3.0, 3.02) > 0.3, "tone right at the cut at 3 s");
    // Onset accuracy: the first loud sample is within 15 ms of 0.5 s.
    let onset = mix.iter().position(|s| s.abs() > 0.05).unwrap() / 2;
    assert!((onset as f64 / f64::from(RATE) - 0.5).abs() < 0.015, "onset at {onset}");
}

#[test]
fn detached_sound_plays_once_and_overlapping_sounds_mix() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let path = make_clip();
    // Detached: picture without sound on the video track, its sound on the
    // audio track. Same level as a single clip.
    let mut f = fixture(&path, &[TrackKind::Video, TrackKind::Audio]);
    let id = f.clip(0, 0.0, 2.0, 1.0, true);
    let ops = edit::detach_sound(&f.project, id, f.tracks[1]).unwrap();
    f.project.apply_all(ops).unwrap();
    let single = peak(&read_all(&mut TimelineAudio::new(Arc::new(f.project), RATE, 2)), 0.1, 0.9);
    assert!(single > 0.4 && single < 0.7, "single level {single}");

    // The same sound on both tracks at once sums: twice the level.
    let mut f = fixture(&path, &[TrackKind::Video, TrackKind::Audio]);
    f.clip(0, 0.0, 2.0, 1.0, true);
    f.clip(1, 0.0, 2.0, 1.0, true);
    let double = peak(&read_all(&mut TimelineAudio::new(Arc::new(f.project), RATE, 2)), 0.1, 0.9);
    assert!((double / single - 2.0).abs() < 0.05, "mixed {double} vs single {single}");

    // A clip with its sound off contributes nothing.
    let mut f = fixture(&path, &[TrackKind::Video]);
    f.clip(0, 0.0, 2.0, 1.0, false);
    assert_eq!(peak(&read_all(&mut TimelineAudio::new(Arc::new(f.project), RATE, 2)), 0.0, 1.0), 0.0);
}

#[test]
fn audio_seek_lands_on_the_timeline_position() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let mut f = fixture(&make_clip(), &[TrackKind::Video]);
    f.clip(0, 0.0, 1.0, 2.0, true); // tone from timeline 1.0 s
    let mut audio = TimelineAudio::new(Arc::new(f.project), RATE, 2);
    for target in [0.8, 0.2, 0.95] {
        audio.seek(target).unwrap();
        let mut out = Vec::new();
        while out.len() < (1.5 * f64::from(RATE)) as usize * 2 && audio.read(&mut out).unwrap() {}
        let onset = out.iter().position(|s| s.abs() > 0.05).unwrap() / 2;
        let want = 1.0 - target;
        assert!((onset as f64 / f64::from(RATE) - want).abs() < 0.015, "seek {target}: onset {onset}");
    }
}

#[test]
fn seeking_reaches_a_final_partial_frame() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    // 1.01 s at 30 fps: frame 30 starts at 1.0 s and is on screen briefly.
    let mut f = fixture(&make_clip(), &[TrackKind::Video]);
    f.clip(0, 0.0, 0.0, 1.01, true);
    let project = Arc::new(f.project);
    let mut video = TimelineVideo::new(project.clone());
    let shown = video.seek(5.0, &|| false).unwrap().unwrap();
    assert!((shown.time - 1.0).abs() < 1e-9, "seek past the end shows {:.4}", shown.time);
    check_frame(&project, 30, &shown.picture, "last frame");
    assert!(video.next(None).unwrap().is_none(), "nothing after the last frame");
}

#[test]
fn splitting_a_clip_leaves_the_sound_sample_identical() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let path = make_clip();
    let mut whole = fixture(&path, &[TrackKind::Video]);
    let id = whole.clip(0, 0.0, 1.0, 2.5, true);
    let mut split = Fixture { project: whole.project.clone(), media: whole.media, tracks: whole.tracks.clone() };
    // Splits inside a mix block and exactly on a block boundary.
    for at in [1.7, 1024.0 * 40.0 / f64::from(RATE)] {
        let target = split.project.tracks[0].clip_at(secs(at)).unwrap().id;
        let ops = edit::split(&split.project, target, secs(at)).unwrap();
        split.project.apply_all(ops).unwrap();
    }
    let _ = id;
    let a = read_all(&mut TimelineAudio::new(Arc::new(whole.project), RATE, 2));
    let b = read_all(&mut TimelineAudio::new(Arc::new(split.project), RATE, 2));
    assert_eq!(a.len(), b.len());
    let first_diff = a.iter().zip(&b).position(|(x, y)| x != y);
    assert_eq!(first_diff, None, "mix differs at sample {:?}", first_diff.map(|i| i / 2));
}

#[test]
fn volume_fades_and_switched_off_tracks_are_heard_and_seen() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let mut f = fixture(&make_clip(), &[TrackKind::Video, TrackKind::Video]);
    // Two seconds of tone, on the lower track under silence without sound.
    let id = f.clip(1, 0.0, 2.0, 2.0, true);
    f.clip(0, 0.0, 0.0, 1.0, false);
    let mix = |p: &Project| read_all(&mut TimelineAudio::new(Arc::new(p.clone()), RATE, 2));
    let full = peak(&mix(&f.project), 0.9, 1.1);
    let mut clip = f.project.clip(id).unwrap().1.clone();
    clip.level = montague_lib::project::Level { gain: -20.0, fade_in: secs(1.0), fade_out: secs(0.5) };
    f.project.apply(Op::SetClip { track: f.tracks[1], clip: clip.clone() }).unwrap();
    let faded = mix(&f.project);
    let at = |t: f64| peak(&faded, t - 0.01, t + 0.01) / full;
    assert!((at(1.2) - 0.1).abs() < 0.01, "20 dB down is a tenth: {}", at(1.2));
    assert!((at(0.5) - 0.05).abs() < 0.01, "half way in: {}", at(0.5));
    assert!((at(1.75) - 0.05).abs() < 0.01, "half way out: {}", at(1.75));
    assert!(peak(&faded, 0.0, 0.005) / full < 0.002);
    clip.level.gain = montague_lib::project::Level::SILENT;
    f.project.apply(Op::SetClip { track: f.tracks[1], clip: clip.clone() }).unwrap();
    assert_eq!(peak(&mix(&f.project), 0.0, 2.0), 0.0);
    clip.level = Default::default();
    f.project.apply(Op::SetClip { track: f.tracks[1], clip }).unwrap();

    let switch = |p: &mut Project, id, muted, hidden| {
        p.apply(Op::SetTrack { id, name: "T".into(), muted, hidden, locked: false, duck: 0.0 }).unwrap();
    };
    // Hiding the top track shows the one below, and leaves the sound.
    switch(&mut f.project, f.tracks[0], false, true);
    let mut video = TimelineVideo::new(Arc::new(f.project.clone()));
    let below = video.seek(0.5, &|| false).unwrap().unwrap();
    assert!((below.picture.top().unwrap().pts - 2.5).abs() < FRAME, "the lower clip's frame, not {}", below.picture.top().unwrap().pts);
    assert!(peak(&mix(&f.project), 0.9, 1.1) > 0.3);
    // Muting leaves the picture.
    switch(&mut f.project, f.tracks[1], true, false);
    assert_eq!(peak(&mix(&f.project), 0.0, 2.0), 0.0);
    let mut video = TimelineVideo::new(Arc::new(f.project));
    assert!(video.seek(0.5, &|| false).unwrap().unwrap().picture.top().is_some());
}

/// The media times of a picture's layers, bottom to top.
fn layer_times(shown: &montague_lib::preview::timeline_video::Shown) -> Vec<f64> {
    shown.picture.layers.iter().map(|l| l.frame.pts).collect()
}

#[test]
fn layers_of_one_file_play_side_by_side() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let mut f = fixture(&make_clip(), &[TrackKind::Video, TrackKind::Video]);
    f.clip(1, 0.0, 0.0, 2.0, true);
    let small = f.clip(0, 0.5, 3.0, 0.5, true);
    f.clip(0, 1.5, 2.0, 0.2, true); // fills the frame
    let mut clip = f.project.clip(small).unwrap().1.clone();
    clip.placement = Placement { x: 0.3, y: 0.3, scale: 0.3, ..Default::default() };
    f.project.apply(Op::SetClip { track: f.tracks[0], clip }).unwrap();
    let want = |i: i64| -> Vec<f64> {
        let at = i as f64 * FRAME;
        match i {
            15..30 => vec![at, at - 0.5 + 3.0],
            45..51 => vec![at - 1.5 + 2.0],
            _ => vec![at],
        }
    };
    let check = |i: i64, shown: &montague_lib::preview::timeline_video::Shown, how: &str| {
        let (got, want) = (layer_times(shown), want(i));
        let same = got.len() == want.len() && got.iter().zip(&want).all(|(a, b)| (a - b).abs() < FRAME / 4.0);
        assert!(same, "{how}: frame {i} shows {got:?}, want {want:?}");
    };
    let project = Arc::new(f.project);
    let mut video = TimelineVideo::new(project.clone());
    check(0, &video.seek(0.0, &|| false).unwrap().unwrap(), "seek");
    let mut index = 0;
    while let Some(shown) = video.next(None).unwrap() {
        index += 1;
        check(index, &shown, "playback");
    }
    assert_eq!(index, 59);
    for index in [20, 46, 5, 29, 30, 16, 55] {
        let shown = video.seek(index as f64 * FRAME + 0.001, &|| false).unwrap().unwrap();
        check(index, &shown, "seek");
        check(index + 1, &video.next(None).unwrap().unwrap(), "after a seek");
    }
    // Trying a placement shows what is below, without a new project.
    let top = project.tracks[0].clips[1].id;
    video.try_on(Some((top, Trying::Placement(Placement { opacity: 0.5, ..Default::default() }))));
    assert_eq!(layer_times(&video.seek(1.55, &|| false).unwrap().unwrap()).len(), 2);
    video.try_on(Some((top, Trying::Placement(Placement { opacity: 0.0, ..Default::default() }))));
    assert_eq!(layer_times(&video.seek(1.55, &|| false).unwrap().unwrap()).len(), 1);
}

impl Fixture {
    /// Has a clip come on with a transition `length` seconds long.
    fn enter(&mut self, id: ClipId, kind: TransitionKind, length: f64) {
        let (track, clip) = self.project.clip(id).unwrap();
        let enter = Some(Transition { kind, length: secs(length), direction: Default::default(), color: montague_lib::project::Color::BLACK });
        let op = Op::SetClip { track: track.id, clip: Clip { enter, ..clip.clone() } };
        self.project.apply(op).unwrap();
    }
}

#[test]
fn a_dissolve_plays_on_into_what_was_cut_off_and_holds_where_there_is_nothing() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let mut f = fixture(&make_clip(), &[TrackKind::Video]);
    f.clip(0, 0.0, 0.0, 1.0, true); // Then 0.2 s more of it.
    let second = f.clip(0, 1.0, 3.0, 1.0, true); // To the end of the file.
    let third = f.clip(0, 2.0, 0.0, 1.0, true); // From its start.
    f.enter(second, TransitionKind::Dissolve, 0.4);
    f.enter(third, TransitionKind::Dissolve, 0.4);
    let project = Arc::new(f.project);
    let check = |t: f64, shown: &montague_lib::preview::timeline_video::Shown, how: &str| {
        let times = layer_times(shown);
        // The old picture below, and the new one fading in over it.
        let want = match t {
            t if (0.8..1.2).contains(&t) => vec![t, t + 2.0],
            t if (1.8..2.2).contains(&t) => vec![(t + 2.0).min(4.0 - FRAME), (t - 2.0).max(0.0)],
            t if t < 1.0 => vec![t],
            t if t < 2.0 => vec![t + 2.0],
            t => vec![t - 2.0],
        };
        assert_eq!(times.len(), want.len(), "{how} {t:.3}: {times:?}");
        for (got, want) in times.iter().zip(&want) {
            assert!((got - want).abs() < FRAME * 0.6, "{how} {t:.3}: {times:?}, want {want:.3}");
        }
        let top = &shown.picture.layers[times.len() - 1];
        if times.len() == 2 {
            let on = (t + FRAME / 2.0 - if t < 1.5 { 0.8 } else { 1.8 }) / 0.4;
            assert!((top.placement.opacity - on).abs() < 1e-3, "{how} {t:.3}: {}", top.placement.opacity);
            assert_eq!(shown.picture.layers[0].placement.opacity, 1.0);
        }
    };
    let mut video = TimelineVideo::new(project.clone());
    let mut shown = video.seek(0.0, &|| false).unwrap();
    let mut index = 0;
    while let Some(s) = shown {
        check(f64::from(index) * FRAME + 1e-9, &s, "playing");
        index += 1;
        shown = video.next(None).unwrap();
    }
    assert_eq!(index, 90);
    for index in [70, 24, 35, 54, 65, 30, 29, 60] {
        check(f64::from(index) * FRAME + 1e-9, &video.seek(f64::from(index) * FRAME, &|| false).unwrap().unwrap(), "seeking");
    }
}

#[test]
fn transitions_mix_the_sound() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let path = make_clip();
    let mix = |kind: Option<TransitionKind>, second: f64| {
        let mut f = fixture(&path, &[TrackKind::Audio]);
        f.clip(0, 0.0, 2.2, 1.0, true);
        let next = f.clip(0, 1.0, second, 0.8, true);
        if let Some(kind) = kind {
            f.enter(next, kind, 0.4);
        }
        read_all(&mut TimelineAudio::new(Arc::new(f.project), RATE, 2))
    };
    // From the tone to silence: heard a little past the cut, going down.
    let cut = mix(None, 0.5);
    assert!(peak(&cut, 1.02, 1.8) < 0.05);
    let crossed = mix(Some(TransitionKind::Dissolve), 0.5);
    assert_eq!(crossed.len(), cut.len());
    let loud = peak(&cut, 0.5, 0.78);
    assert!(loud > 0.3, "the tone is there: {loud}");
    assert!((peak(&crossed, 0.5, 0.78) - loud).abs() < 0.02, "as loud as before until then");
    let half = peak(&crossed, 0.99, 1.01);
    assert!((half - loud * std::f32::consts::FRAC_1_SQRT_2).abs() < 0.04, "half way: {half}");
    assert!(peak(&crossed, 1.15, 1.19) < 0.35 && peak(&crossed, 1.15, 1.19) > 0.05);
    assert!(peak(&crossed, 1.21, 1.8) < 0.05);
    // A dip is silent at the cut and doesn't reach past it.
    let dipped = mix(Some(TransitionKind::Dip), 0.5);
    assert!(peak(&dipped, 0.995, 1.8) < 0.06);
    assert!((peak(&dipped, 0.895, 0.905) - loud / 2.0).abs() < 0.04, "half way down");
    // Where the recording carries on through the cut, nothing changes.
    let (plain, crossed) = (mix(None, 3.2), mix(Some(TransitionKind::Dissolve), 3.2));
    let most = plain.iter().zip(&crossed).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
    assert!(most < 0.02, "differs by up to {most}");
}

impl Fixture {
    /// Has a clip play its media at another speed, over the same time.
    fn speed(&mut self, id: ClipId, speed: Speed, source_in: f64) {
        let (track, clip) = self.project.clip(id).unwrap();
        let op = Op::SetClip { track: track.id, clip: Clip { speed, source_in: secs(source_in), ..clip.clone() } };
        self.project.apply(op).unwrap();
    }
}

#[test]
fn clips_play_faster_slower_backwards_and_held() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let mut f = fixture(&make_clip(), &[TrackKind::Video]);
    for (i, (speed, source_in)) in [(2000, 1.0), (500, 0.5), (-1000, 2.0), (-2000, 0.0), (0, 3.0), (1000, 3.0)].into_iter().enumerate() {
        let id = f.clip(0, i as f64, 0.0, 1.0, false);
        f.speed(id, Speed(speed), source_in);
    }
    let project = Arc::new(f.project);
    // The media frame for timeline frame `i`.
    let want = |i: i64| {
        let into = i % 30;
        match i / 30 {
            0 => 30 + into * 2,
            1 => 15 + into / 2,
            2 => 89 - into,
            3 => 58 - into * 2,
            4 => 90,
            _ => 90 + into,
        }
    };
    let check = |i: i64, shown: &montague_lib::preview::timeline_video::Shown, how: &str| {
        let got = (shown.picture.top().unwrap().pts / FRAME).round() as i64;
        assert_eq!(got, want(i), "{how} frame {i}");
    };
    let mut video = TimelineVideo::new(project.clone());
    let mut shown = video.seek(0.0, &|| false).unwrap();
    let mut index = 0;
    while let Some(s) = shown {
        check(index, &s, "playing");
        index += 1;
        shown = video.next(None).unwrap();
    }
    assert_eq!(index, 180);
    for i in [100, 10, 75, 119, 45, 130, 60, 89, 90, 29] {
        check(i, &video.seek(i as f64 * FRAME, &|| false).unwrap().unwrap(), "seeking");
    }
}

#[test]
fn sound_follows_the_speed_at_its_own_pitch() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let path = make_clip();
    // The tone starts 2 s in. How it sounds from `source_in`, for 1 s.
    let mix = |speed: i32, source_in: f64, split: bool| {
        let mut f = fixture(&path, &[TrackKind::Audio]);
        let id = f.clip(0, 0.0, 0.0, 1.0, true);
        f.speed(id, Speed(speed), source_in);
        if split {
            let ops = edit::split(&f.project, id, secs(0.7)).unwrap();
            f.project.apply_all(ops).unwrap();
        }
        read_all(&mut TimelineAudio::new(Arc::new(f.project), RATE, 2))
    };
    let pitch = |samples: &[f32], a: f64, b: f64| {
        let at = |t: f64| (t * f64::from(RATE)) as usize * 2;
        let left: Vec<f32> = samples[at(a)..at(b)].iter().step_by(2).copied().collect();
        left.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count() as f64 / (b - a)
    };
    for (speed, source_in, starts) in [(2000, 1.0, 0.5), (500, 1.75, 0.5)] {
        let sound = mix(speed, source_in, false);
        assert_eq!(sound.len(), RATE as usize * 2);
        assert!(peak(&sound, 0.0, starts - 0.05) < 0.05 && peak(&sound, starts + 0.05, 0.95) > 0.3, "{speed}: from {starts} s");
        assert!((pitch(&sound, 0.6, 0.95) - 440.0).abs() < 12.0, "{speed}: {} Hz", pitch(&sound, 0.6, 0.95));
        assert_eq!(sound, mix(speed, source_in, true), "{speed}: a split isn't heard");
    }
    // Backwards the tone comes first and stops.
    for (speed, source_in, stops) in [(-1000, 1.5, 0.5), (-2000, 1.0, 0.5)] {
        let sound = mix(speed, source_in, false);
        assert!(peak(&sound, 0.02, stops - 0.05) > 0.3 && peak(&sound, stops + 0.05, 1.0) < 0.05, "{speed}: until {stops} s");
        assert!((pitch(&sound, 0.05, 0.45) - 440.0).abs() < 12.0, "{speed}: {} Hz", pitch(&sound, 0.05, 0.45));
        assert_eq!(sound, mix(speed, source_in, true), "{speed}: a split isn't heard");
    }
}

#[test]
fn a_reversed_clip_is_silent_once_back_at_the_start() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    // The tone file reversed down to its very start, dissolving into silence.
    let mut f = fixture(&make_clip(), &[TrackKind::Audio]);
    let a = f.clip(0, 0.0, 0.0, 2.5, true);
    f.speed(a, Speed(-1000), 0.0);
    let b = f.clip(0, 2.5, 0.5, 1.0, true);
    let (track, clip) = f.project.clip(b).unwrap();
    let enter = Some(Transition { kind: TransitionKind::Dissolve, length: secs(1.0), direction: Default::default(), color: montague_lib::project::Color { r: 0, g: 0, b: 0, a: 255 } });
    let op = Op::SetClip { track: track.id, clip: Clip { enter, ..clip.clone() } };
    f.project.apply(op).unwrap();
    let mut sound = TimelineAudio::new(Arc::new(f.project), RATE, 2);
    let whole = read_all(&mut sound);
    // Starting past its end sounds the same as playing up to there.
    sound.seek(2.7).unwrap();
    let rest = read_all(&mut sound);
    let tail = &whole[whole.len() - rest.len()..];
    assert!(rest.iter().zip(tail).all(|(a, b)| (a - b).abs() < 1e-3));
}

/// Keyframes `at` seconds into the clip, going evenly from one to the next.
fn keys(prop: &str, values: &[(f64, f64)]) -> Keys {
    let list: Vec<Key> = values.iter().map(|&(at, value)| Key { at: secs(at), value, ease: Ease::Linear }).collect();
    serde_json::from_value(serde_json::json!({ prop: list })).unwrap()
}

#[test]
fn a_picture_with_keyframes_moves_as_it_plays() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let mut f = fixture(&make_clip(), &[TrackKind::Video, TrackKind::Video]);
    f.clip(1, 0.0, 0.0, 2.0, false);
    let top = f.clip(0, 0.0, 1.0, 2.0, false);
    let clip = f.project.clip(top).unwrap().1.clone();
    let clip = Clip { keys: keys("opacity", &[(0.5, 0.0), (1.5, 1.0)]), ..clip };
    f.project.apply(Op::SetClip { track: f.tracks[0], clip }).unwrap();
    let mut video = TimelineVideo::new(Arc::new(f.project));
    let mut shown = video.seek(0.0, &|| false).unwrap().unwrap();
    for index in 0..60 {
        let t = index as f64 * FRAME;
        let layers = &shown.picture.layers;
        let want = (t - 0.5).clamp(0.0, 1.0);
        // Unseen it isn't drawn, and solid it hides the one below.
        let count = if want < 1e-9 || want > 1.0 - 1e-9 { 1 } else { 2 };
        assert_eq!(layers.len(), count, "frame {index}");
        if count == 2 {
            assert!((layers[1].placement.opacity - want).abs() < 1e-6, "frame {index}: {}", layers[1].placement.opacity);
        }
        match video.next(None).unwrap() {
            Some(next) => shown = next,
            None => assert_eq!(index, 59),
        }
    }
}

#[test]
fn a_volume_with_keyframes_changes_without_steps() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let mut f = fixture(&make_clip(), &[TrackKind::Audio]);
    let plain = f.clip(0, 0.0, ONSET, 1.5, true);
    let as_is = read_all(&mut TimelineAudio::new(Arc::new(f.project.clone()), RATE, 1));
    let clip = f.project.clip(plain).unwrap().1.clone();
    let clip = Clip { keys: keys("gain", &[(0.5, 0.0), (1.0, -20.0)]), ..clip };
    f.project.apply(Op::SetClip { track: f.tracks[0], clip }).unwrap();
    let project = Arc::new(f.project);
    let changed = read_all(&mut TimelineAudio::new(project.clone(), RATE, 1));
    assert_eq!(changed.len(), as_is.len());
    for (i, (a, b)) in as_is.iter().zip(&changed).enumerate() {
        let t = i as f64 / f64::from(RATE);
        let want = a * 10f64.powf(-((t - 0.5) / 0.5).clamp(0.0, 1.0)) as f32;
        assert!((b - want).abs() < 1e-3, "sample {i}: {b}, want {want}");
    }
    // The same from wherever it starts.
    let mut audio = TimelineAudio::new(project, RATE, 1);
    audio.seek(0.7).unwrap();
    let from = (0.7 * f64::from(RATE)) as usize;
    let late = read_all(&mut audio);
    assert!(late.iter().zip(&changed[from..]).skip(2000).all(|(a, b)| (a - b).abs() < 1e-2));
}

/// Music at a steady level is lowered while the others are heard, is all the
/// way down when they start, comes back after, and sounds the same from
/// wherever it is played.
#[test]
fn a_ducked_track_drops_under_the_others_wherever_playback_starts() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let mut f = fixture(&make_clip(), &[TrackKind::Video, TrackKind::Audio]);
    // The other sound: on for 0.5 s, 0.3 s off, on for 0.5 s, then quiet.
    f.clip(0, 2.0, 2.2, 0.5, true);
    f.clip(0, 2.8, 2.2, 0.5, true);
    // The music, from 0 to 6 s.
    for i in 0..6 {
        f.clip(1, f64::from(i), 2.5, 1.0, true);
    }
    let duck = |p: &mut Project, id, duck| {
        p.apply(Op::SetTrack { id, name: "T".into(), muted: false, hidden: false, locked: false, duck }).unwrap();
    };
    let mix = |p: &Project| read_all(&mut TimelineAudio::new(Arc::new(p.clone()), RATE, 2));
    let speech = {
        let mut only = f.project.clone();
        only.apply(Op::SetTrack { id: f.tracks[1], name: "T".into(), muted: true, hidden: false, locked: false, duck: 0.0 }).unwrap();
        mix(&only)
    };
    let plain = mix(&f.project);
    duck(&mut f.project, f.tracks[1], 12.0);
    let ducked = mix(&f.project);
    assert_eq!(ducked.len(), plain.len());
    // The music in each, without the other sound.
    let music = |m: &[f32]| -> Vec<f32> { m.iter().zip(speech.iter().chain(std::iter::repeat(&0.0))).map(|(a, b)| a - b).collect() };
    let (before, after) = (music(&plain), music(&ducked));
    let drop = |a: f64, b: f64| 20.0 * f64::from(peak(&after, a, b) / peak(&before, a, b)).log10();
    assert!(drop(0.1, 1.7).abs() < 0.05, "alone: {}", drop(0.1, 1.7));
    for (a, b) in [(2.0, 2.5), (2.5, 2.8), (2.8, 3.3), (3.4, 4.0)] {
        assert!((drop(a, b) + 12.0).abs() < 0.1, "from {a} to {b}: {}", drop(a, b));
    }
    assert!((-8.0..-4.0).contains(&drop(4.39, 4.41)), "on the way back up: {}", drop(4.39, 4.41));
    assert!(drop(4.8, 5.9).abs() < 0.05, "back: {}", drop(4.8, 5.9));

    for at in [0.0, 1.9, 2.65, 3.7, 4.4, 5.0037, 1.0] {
        let mut audio = TimelineAudio::new(Arc::new(f.project.clone()), RATE, 2);
        audio.seek(at).unwrap();
        let from = read_all(&mut audio);
        let whole = &ducked[(at * f64::from(RATE)) as usize * 2..];
        assert_eq!(from.len(), whole.len(), "from {at}");
        let off = from.iter().zip(whole).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
        assert!(off < 0.02, "from {at}: {off}");
    }

    // Nothing to go under.
    duck(&mut f.project, f.tracks[0], 12.0);
    assert_eq!(mix(&f.project), plain);
}
