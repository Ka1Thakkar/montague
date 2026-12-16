//! Headless tests for cached frame stepping and audio decoding. Clips are
//! generated with the `ffmpeg` CLI; the tests are skipped when it isn't
//! installed.

use std::path::PathBuf;
use std::process::Command;

use montague_lib::preview::audio::AudioDecoder;
use montague_lib::preview::decode;
use montague_lib::preview::frames::FrameSource;

const FPS: f64 = 30.0;
const FRAME: f64 = 1.0 / FPS;
/// Where the tone starts in the generated clips' audio.
const ONSET: f64 = 2.0;

fn ffmpeg_available() -> bool {
    Command::new("ffmpeg").arg("-version").output().is_ok_and(|o| o.status.success())
}

/// A 4 s, 30 fps long-GOP H.264 clip with AAC audio that is silent until
/// [`ONSET`], then a 440 Hz tone. `offset` shifts the container timestamps.
fn make_clip(name: &str, offset: f64) -> PathBuf {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("montague-frames-audio-tests");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    let tone = format!("aevalsrc=if(gte(t\\,{ONSET})\\,0.8*sin(2*PI*440*t)\\,0):s=48000");
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(["-f", "lavfi", "-i", "testsrc=size=320x240:rate=30"])
        .args(["-f", "lavfi", "-i", &tone])
        .args(["-t", "4"])
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-g", "60", "-bf", "2", "-pix_fmt", "yuv420p"])
        .args(["-c:a", "aac"])
        .args(["-output_ts_offset", &offset.to_string()])
        .arg(&path)
        .status()
        .expect("run ffmpeg");
    assert!(status.success(), "ffmpeg failed to make {name}");
    path
}

fn expected_frame(t: f64) -> f64 {
    ((t + 1e-6) / FRAME).floor() * FRAME
}

#[test]
fn stepping_backward_is_exact_and_served_from_the_cache() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    decode::init().unwrap();
    let (mut source, _) = FrameSource::open(&make_clip("step-back.mp4", 0.0)).unwrap();
    // Late in the second GOP, so each uncached step back decodes ~50 frames.
    let from = 3.8;
    let mut decoded = 0;
    let mut hits = 0;
    for i in 0..30 {
        let t = expected_frame(from) - i as f64 * FRAME;
        let seek = source.seek(t).unwrap().expect("frame");
        assert!(seek.exact);
        assert!(
            (seek.frame.pts - expected_frame(t)).abs() < FRAME / 4.0,
            "step to {t:.4}: got {:.4}",
            seek.frame.pts
        );
        decoded += seek.decoded;
        hits += usize::from(seek.cached);
    }
    assert!(hits >= 29, "only {hits} of 30 backward steps hit the cache");
    assert!(decoded < 60, "decoded {decoded} frames for 30 backward steps");
}

#[test]
fn playback_after_a_cached_seek_continues_from_that_frame() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    decode::init().unwrap();
    let (mut source, _) = FrameSource::open(&make_clip("cached-play.mp4", 0.0)).unwrap();
    source.seek(3.0).unwrap().expect("frame");
    // Back one second: answered from the cache, the decoder is elsewhere.
    let seek = source.seek(2.0).unwrap().expect("frame");
    assert!(seek.cached);
    for i in 1..=5 {
        let frame = source.next(None).unwrap().expect("next frame");
        let want = expected_frame(2.0) + i as f64 * FRAME;
        assert!((frame.pts - want).abs() < FRAME / 4.0, "frame {i}: got {:.4}, want {want:.4}", frame.pts);
    }
}

#[test]
fn playback_drops_frames_behind_the_clock() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    decode::init().unwrap();
    let (mut source, _) = FrameSource::open(&make_clip("drop.mp4", 0.0)).unwrap();
    source.seek(1.0).unwrap().expect("frame");
    let frame = source.next(Some(1.2)).unwrap().expect("next frame");
    // The first frame still on screen at 1.2 s, not 1.0 s + one frame.
    assert!((frame.pts - expected_frame(1.2)).abs() < FRAME / 4.0, "got {:.4}", frame.pts);
}

/// Seconds from the start of `samples` until the tone is audible.
fn onset_secs(samples: &[f32], rate: u32, channels: u16) -> Option<f64> {
    let i = samples.iter().position(|s| s.abs() > 0.05)?;
    Some((i / usize::from(channels)) as f64 / f64::from(rate))
}

fn read_secs(decoder: &mut AudioDecoder, secs: f64) -> Vec<f32> {
    let want = (secs * f64::from(decoder.rate())) as usize * usize::from(decoder.channels());
    let mut out = Vec::new();
    while out.len() < want && decoder.read(&mut out).unwrap() {}
    out
}

fn check_audio(offset: f64, rate: u32, channels: u16) {
    decode::init().unwrap();
    let path = make_clip(&format!("audio-{offset}-{rate}-{channels}.mp4"), offset);
    let (source, _) = FrameSource::open(&path).unwrap();
    let (mut audio, codec) =
        AudioDecoder::open(&path, source.media().origin(), rate, channels).unwrap().expect("audio stream");
    assert_eq!(codec, "aac");

    // From the start: the tone begins at ONSET on the video's timeline.
    let all = read_secs(&mut audio, 3.0);
    let onset = onset_secs(&all, rate, channels).expect("tone");
    assert!((onset - ONSET).abs() < 0.015, "tone at {onset:.4}, want {ONSET}");

    // After seeks both ways, output starts exactly at the target.
    for target in [1.9, 0.5, 1.75] {
        audio.seek(target).unwrap();
        let out = read_secs(&mut audio, ONSET - target + 0.2);
        let onset = onset_secs(&out, rate, channels).expect("tone");
        let want = ONSET - target;
        assert!((onset - want).abs() < 0.015, "seek {target}: tone after {onset:.4}, want {want:.4}");
    }
}

#[test]
fn audio_lines_up_with_the_video_timeline() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    check_audio(0.0, 48_000, 2);
}

#[test]
fn audio_lines_up_when_the_streams_start_late_and_need_resampling() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    check_audio(10.0, 44_100, 2);
}

#[test]
fn a_clip_without_audio_has_no_decoder() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    decode::init().unwrap();
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("montague-frames-audio-tests").join("silent.mp4");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi"])
        .args(["-i", "testsrc=size=160x120:rate=30", "-t", "1", "-c:v", "libx264", "-preset", "ultrafast"])
        .arg(&path)
        .status()
        .unwrap();
    assert!(status.success());
    assert!(AudioDecoder::open(&path, 0.0, 48_000, 2).unwrap().is_none());
}

#[test]
fn audio_starting_long_after_the_video_keeps_its_place() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    decode::init().unwrap();
    // Video from 0 s; a tone that starts 12 s in, as its own late stream.
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("montague-frames-audio-tests").join("late-audio.mp4");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(["-f", "lavfi", "-i", "testsrc=size=160x120:rate=30:duration=14"])
        .args(["-itsoffset", "12", "-f", "lavfi", "-i", "sine=f=440:sample_rate=48000:duration=1"])
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-c:a", "aac"])
        .arg(&path)
        .status()
        .unwrap();
    assert!(status.success());
    let (source, _) = FrameSource::open(&path).unwrap();
    let (mut audio, _) = AudioDecoder::open(&path, source.media().origin(), 48_000, 2).unwrap().expect("audio");
    let out = read_secs(&mut audio, 12.5);
    let onset = onset_secs(&out, 48_000, 2).expect("tone");
    assert!((onset - 12.0).abs() < 0.03, "tone at {onset:.4}, want 12.0");
}

#[test]
fn resampled_audio_keeps_its_tail() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    decode::init().unwrap();
    let path = make_clip("tail.mp4", 0.0);
    let (source, _) = FrameSource::open(&path).unwrap();
    let (mut audio, _) = AudioDecoder::open(&path, source.media().origin(), 44_100, 2).unwrap().expect("audio");
    let mut out = Vec::new();
    while audio.read(&mut out).unwrap() {}
    let secs = out.len() as f64 / 2.0 / 44_100.0;
    assert!((secs - 4.0).abs() < 0.03, "decoded {secs:.4} s of a 4 s track");
    // The tone runs to the end, so the sound must last as long as FFmpeg's
    // own decoding of the file says. (Encoders differ in how they end the
    // track, so the file, not a fixed time, is the reference.)
    let reference = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-i"])
        .arg(&path)
        .args(["-map", "0:a", "-f", "f32le", "-ac", "2", "-ar", "44100", "-"])
        .output()
        .expect("run ffmpeg");
    assert!(reference.status.success());
    let theirs: Vec<f32> = reference.stdout.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
    let last_sound = |samples: &[f32]| samples.iter().rposition(|s| s.abs() > 0.1).map(|i| i / 2).unwrap_or(0);
    let (ours, theirs) = (last_sound(&out), last_sound(&theirs));
    // Within 5 ms: a resampler that keeps its last samples would lose more.
    assert!(ours.abs_diff(theirs) <= 220, "our sound ends at sample {ours}, FFmpeg's at {theirs}");
    assert!(theirs as f64 / 44_100.0 > 3.9, "the reference ends early ({theirs})");
}
