//! Headless tests of the media index. Footage is generated with the `ffmpeg`
//! CLI; the tests are skipped when it isn't installed.

use std::path::Path;
use std::process::Command;

use montague_lib::index::{loudness, peaks};

fn ffmpeg_available() -> bool {
    Command::new("ffmpeg").arg("-version").output().is_ok_and(|o| o.status.success())
}

#[test]
fn silences_are_found_on_the_media_clock() {
    if !ffmpeg_available() {
        return;
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("montague-index-tests-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("speech.mp4");
    // Tone from 0 to 1 s, quiet to 2.5 s, tone to 3 s, quiet to 4 s; with
    // a picture so the audio is aligned to the video's clock.
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(["-f", "lavfi", "-i", "testsrc=size=160x120:rate=25", "-t", "4"])
        .args(["-f", "lavfi", "-i", "aevalsrc=if(lt(t\\,1)+between(t\\,2.5\\,3)\\,0.5*sin(2*PI*300*t)\\,0.0005*sin(2*PI*50*t)):s=48000", "-t", "4"])
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-c:a", "aac"])
        .arg(&path)
        .status()
        .expect("run ffmpeg");
    assert!(status.success());

    // The waveform shows the same, and is measured once.
    let cache = dir.join("waveforms");
    let peaks = peaks::cached(&cache, &path).unwrap();
    assert!((peaks.len() as f64 / peaks::PER_SEC as f64 - 4.0).abs() < 0.05, "{}", peaks.len());
    let at = |t: f64| peaks[(t * peaks::PER_SEC as f64) as usize];
    // Half of full scale, as its square root.
    assert!([0.5, 2.75].iter().all(|&t| at(t).abs_diff(180) < 8), "{} {}", at(0.5), at(2.75));
    assert!([1.5, 3.5].iter().all(|&t| at(t) < 15), "{} {}", at(1.5), at(3.5));
    let kept: Vec<_> = std::fs::read_dir(&cache).unwrap().map(|f| f.unwrap().path()).collect();
    assert_eq!(kept.len(), 1);
    std::fs::write(&kept[0], [7]).unwrap();
    assert_eq!(peaks::cached(&cache, &path).unwrap(), [7]);

    let l = loudness::measure(&path, &mut |_| true).unwrap().expect("it has sound");
    assert!((l.duration() - 4.0).abs() < 0.05, "{}", l.duration());
    let s = l.silences(-40.0, 0.3, 0.0);
    assert_eq!(s.len(), 2, "{s:?}");
    // Encoder delay and AAC's edges blur them by a few windows.
    assert!((s[0].start - 1.0).abs() < 0.05 && (s[0].end - 2.5).abs() < 0.05, "{s:?}");
    assert!((s[1].start - 3.0).abs() < 0.05 && s[1].end > 3.9, "{s:?}");
    assert!(s.iter().all(|s| s.peak_db < -40.0));
}

/// Speech from the system's text-to-speech, after `lead` seconds of quiet,
/// with a picture so the sound is on the video's clock. `None` where there's
/// no `say` (macOS's) or no ffmpeg.
fn speech(dir: &Path, text: &str, lead: f64) -> Option<std::path::PathBuf> {
    if !ffmpeg_available() || Command::new("say").arg("--version").output().is_err() {
        return None;
    }
    let voice = dir.join("voice.aiff");
    assert!(Command::new("say").arg("-o").arg(&voice).arg(text).status().ok()?.success());
    let path = dir.join("speech.mp4");
    let delay = format!("adelay={}:all=1,apad=pad_dur=1", (lead * 1000.0) as u64);
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(["-f", "lavfi", "-i", "testsrc=size=160x120:rate=25"])
        .arg("-i")
        .arg(&voice)
        .args(["-filter:a", &delay, "-shortest"])
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-c:a", "aac"])
        .arg(&path)
        .status()
        .expect("run ffmpeg");
    assert!(status.success());
    Some(path)
}

/// Needs a whisper.cpp model: set `MONTAGUE_WHISPER_MODEL` to a GGML file
/// (the tiny one is enough). Skipped without one.
#[test]
fn speech_is_transcribed_with_word_times_on_the_media_clock() {
    use montague_lib::index::transcript::{Model, Status, Transcripts};
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;

    let Some(model_file) = std::env::var_os("MONTAGUE_WHISPER_MODEL") else { return };
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("montague-transcript-tests-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let Some(path) = speech(&dir, "The quick brown fox jumps over the lazy dog.", 2.0) else { return };

    let model = Model::load("test", Path::new(&model_file)).unwrap();
    let mut progress = Vec::new();
    let transcript = model.transcribe(&path, &mut |f| progress.push(f), &AtomicBool::new(false)).unwrap().expect("it has sound");
    let words: Vec<_> = transcript.words().collect();
    assert!(transcript.search("lazy dog").len() == 1, "{transcript:?}");
    assert_eq!(transcript.language, "en");
    // The speech starts after two seconds of quiet.
    let fox = &transcript.search("fox")[0];
    assert!(words[0].start >= 1.7, "{words:?}");
    assert!(fox.start > words[0].start && fox.end > fox.start && fox.end < 6.0, "{fox:?}");
    assert!(words.windows(2).all(|w| w[0].start <= w[1].start), "{words:?}");

    // The worker: needs a model, then makes it, then finds it on disk.
    let cache = dir.join("transcripts");
    let transcripts = Transcripts::start(cache.clone(), |_| {});
    transcripts.request(&path);
    assert_eq!(transcripts.status(&path), Some(Status::NeedsModel));
    transcripts.set_model(Some(("test".into(), model_file.clone().into())));
    assert_eq!(transcripts.wait(&path, Duration::from_secs(120)), Some(Status::Ready));
    assert_eq!(transcripts.get(&path).unwrap().segments, transcript.segments);
    transcripts.stop();
    assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 1);

    let again = Transcripts::start(cache, |_| {});
    again.set_model(Some(("test".into(), "/nowhere/model.bin".into())));
    again.request(&path);
    assert_eq!(again.wait(&path, Duration::from_secs(10)), Some(Status::Ready), "read back from disk without loading the model");
    again.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

/// Choosing another model does the finished files again with it, keeping the
/// old transcript readable until then. Uses transcripts already on disk, so
/// no model is loaded.
#[test]
fn a_new_model_transcribes_finished_files_again() {
    use montague_lib::index::transcript::{Status, Transcript, Transcripts};
    use std::time::Duration;

    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("montague-model-switch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let media = dir.join("talk.mp4");
    std::fs::write(&media, b"not really a video").unwrap();
    let key = montague_lib::index::cache_key(&media).unwrap();
    for model in ["small", "large"] {
        let t = Transcript { language: "en".into(), model: model.into(), segments: vec![] };
        std::fs::write(dir.join(format!("{key}.{model}.json")), serde_json::to_vec(&Some(t)).unwrap()).unwrap();
    }

    let transcripts = Transcripts::start(dir.clone(), |_| {});
    transcripts.set_model(Some(("small".into(), "/nowhere/small.bin".into())));
    transcripts.request(&media);
    assert_eq!(transcripts.wait(&media, Duration::from_secs(10)), Some(Status::Ready));
    assert_eq!(transcripts.get(&media).unwrap().model, "small");

    transcripts.set_model(Some(("large".into(), "/nowhere/large.bin".into())));
    assert_eq!(transcripts.wait(&media, Duration::from_secs(10)), Some(Status::Ready));
    assert_eq!(transcripts.get(&media).unwrap().model, "large");
    transcripts.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_file_has_the_known_checksum() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("montague-sha-tests-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("abc");
    std::fs::write(&file, b"abc").unwrap();
    let sum = montague_lib::index::models::sha256(&file);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(sum.unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
}

#[test]
fn a_file_changed_in_place_is_measured_again() {
    if !ffmpeg_available() {
        return;
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("montague-index-change-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("tone.m4a");
    let make = |seconds: &str| {
        let status = Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-y"])
            .args(["-f", "lavfi", "-i", "sine=frequency=300:sample_rate=48000", "-t", seconds, "-c:a", "aac"])
            .arg(&path)
            .status()
            .expect("run ffmpeg");
        assert!(status.success());
    };
    let index = montague_lib::index::Index::default();
    make("2");
    let first = index.loudness(&path).unwrap().unwrap().duration();
    make("3");
    let second = index.loudness(&path).unwrap().unwrap().duration();
    let _ = std::fs::remove_dir_all(&dir);
    assert!((first - 2.0).abs() < 0.1 && (second - 3.0).abs() < 0.1, "{first} then {second}");
}

fn ffmpeg_make(path: &Path, args: &[&str]) {
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(args)
        .arg(path)
        .status()
        .expect("run ffmpeg");
    assert!(status.success());
}

#[test]
fn shots_are_found_at_cuts_and_not_in_moving_pictures() {
    if !ffmpeg_available() {
        return;
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("montague-shots-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("cuts.mp4");
    // Moving test pattern, then bars, then a continuous zoom into a fractal
    // (all change, no cut), then the moving pattern again: cuts at 2, 4
    // and 7 s at 25 fps.
    ffmpeg_make(
        &path,
        &[
            "-f", "lavfi", "-i", "testsrc2=size=320x180:rate=25:duration=2",
            "-f", "lavfi", "-i", "smptebars=size=320x180:rate=25:duration=2",
            "-f", "lavfi", "-i", "mandelbrot=size=320x180:rate=25,trim=duration=3",
            "-f", "lavfi", "-i", "testsrc=size=320x180:rate=25:duration=2",
            "-filter_complex", "[0:v][1:v][2:v][3:v]concat=n=4:v=1:a=0,format=yuv420p[v]",
            "-map", "[v]", "-c:v", "libx264", "-preset", "ultrafast", "-g", "250",
        ],
    );
    let shots = montague_lib::index::shots::detect(&path, &mut |_| true).unwrap().expect("it has a picture");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(shots.cuts.len(), 3, "{shots:?}");
    for (cut, want) in shots.cuts.iter().zip([2.0, 4.0, 7.0]) {
        assert!((cut - want).abs() < 0.01, "{shots:?}");
    }
    assert!((shots.duration - 9.0).abs() < 0.05, "{shots:?}");
    assert_eq!(shots.spans().len(), 4);
}

#[test]
fn a_still_is_a_jpeg_in_the_display_shape_with_true_colours() {
    if !ffmpeg_available() {
        return;
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("montague-stills-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // HD orange encoded with the BT.709 matrix, stored anamorphic: 960×720
    // pixels at 4:3 shown 1280×720.
    let path = dir.join("orange.mp4");
    ffmpeg_make(
        &path,
        &[
            "-f", "lavfi", "-i", "color=c=0xE06010:size=960x720:rate=25", "-t", "1",
            "-vf", "scale=out_color_matrix=bt709:out_range=tv,format=yuv420p,setsar=4/3",
            "-colorspace", "bt709", "-c:v", "libx264", "-preset", "ultrafast", "-qp", "0",
        ],
    );
    let frame = montague_lib::index::stills::media_frame(&path, 0.5).unwrap();
    let jpeg = montague_lib::index::stills::jpeg(&frame, 320).unwrap();
    assert_eq!(&jpeg[..2], &[0xFF, 0xD8]);
    let still = dir.join("still.jpg");
    std::fs::write(&still, &jpeg).unwrap();
    let out = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-i"])
        .arg(&still)
        .args(["-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
        .output()
        .expect("run ffmpeg");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(out.status.success());
    // 320×180 is 16:9.
    assert_eq!(out.stdout.len(), 320 * 180 * 3);
    let i = (90 * 320 + 160) * 3;
    let rgb = [out.stdout[i], out.stdout[i + 1], out.stdout[i + 2]].map(i32::from);
    for (got, want) in rgb.iter().zip([0xE0, 0x60, 0x10]) {
        assert!((got - want).abs() <= 8, "{rgb:?}");
    }
}

#[test]
fn descriptions_are_kept_searched_and_replaced() {
    use montague_lib::index::descriptions::{DescribeError, Descriptions};
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("montague-descriptions-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // Any file will do: descriptions are keyed by the file, not read from it.
    let media = dir.join("talk.mp4");
    std::fs::write(&media, b"not really video").unwrap();
    let store = dir.join("store");

    let d = Descriptions::in_dir(store.clone());
    d.describe(&media, 0.0, 4.0, "Wide shot of a kitchen, a woman at the counter", "Claude Code").unwrap();
    d.describe(&media, 4.0, 9.5, "Close-up: hands chopping onions", "Claude Code").unwrap();
    assert_eq!(d.describe(&media, 5.0, 5.0, "nothing", "Claude Code"), Err(DescribeError::BadSpan));
    assert_eq!(d.describe(&media, 1.0, 2.0, "  ", "Claude Code"), Err(DescribeError::Empty));

    // Kept on disk: a new store (a later session) finds them.
    let later = Descriptions::in_dir(store.clone());
    let found = later.search(&media, "KITCHEN woman");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].start, 0.0);
    assert!(later.search(&media, "kitchen onions").is_empty(), "every word must appear");
    assert_eq!(later.between(&media, 5.0, 6.0).len(), 1);

    // The same stretch by the same author is a correction.
    later.describe(&media, 4.0, 9.5, "Close-up: hands chopping garlic", "Claude Code").unwrap();
    let all = later.between(&media, 0.0, f64::INFINITY);
    assert_eq!(all.len(), 2);
    assert!(all[1].text.contains("garlic"));

    // An edited file is a different file.
    std::fs::write(&media, b"something else entirely").unwrap();
    assert!(Descriptions::in_dir(store).between(&media, 0.0, f64::INFINITY).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}
