//! Headless tests of the media index. Footage is generated with the `ffmpeg`
//! CLI; the tests are skipped when it isn't installed.

use std::path::Path;
use std::process::Command;

use montague_lib::index::loudness;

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

    let l = loudness::measure(&path, &mut |_| true).unwrap().expect("it has sound");
    assert!((l.duration() - 4.0).abs() < 0.05, "{}", l.duration());
    let s = l.silences(-40.0, 0.3, 0.0);
    assert_eq!(s.len(), 2, "{s:?}");
    // Encoder delay and AAC's edges blur them by a few windows.
    assert!((s[0].start - 1.0).abs() < 0.05 && (s[0].end - 2.5).abs() < 0.05, "{s:?}");
    assert!((s[1].start - 3.0).abs() < 0.05 && s[1].end > 3.9, "{s:?}");
    assert!(s.iter().all(|s| s.peak_db < -40.0));
}
