//! Headless tests of recording a voice-over: the file a take becomes, and
//! where its clip goes. The microphone itself isn't used.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use montague_lib::preview::audio::AudioDecoder;
use montague_lib::preview::decode;
use montague_lib::project::session::{Edit, Probe, Session};
use montague_lib::project::{ClipId, Time, Track, TrackKind};
use montague_lib::voice::{Take, lead};

const RATE: u32 = 48_000;

fn folder(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// A second of a tone on each channel, as loud as given.
fn tone(levels: &[f32]) -> Vec<f32> {
    (0..RATE).flat_map(|i| levels.iter().map(move |l| l * (i as f32 * 0.05).sin())).collect()
}

fn record(dir: &Path, levels: &[f32]) -> Option<PathBuf> {
    let mut take = Take::start(dir, RATE, levels.len() as u16).unwrap();
    for part in tone(levels).chunks(480 * levels.len()) {
        take.write(part).unwrap();
    }
    take.finish().unwrap()
}

fn peak(path: &Path) -> f32 {
    let (mut sound, _) = AudioDecoder::open_aligned(path, RATE, 1).unwrap().unwrap();
    let mut samples = Vec::new();
    while sound.read(&mut samples).unwrap() {}
    assert_eq!(samples.len(), RATE as usize);
    samples.iter().fold(0.0, |p, s| p.max(s.abs()))
}

#[test]
fn a_take_becomes_a_file_with_the_voice_in_the_middle() {
    decode::init().unwrap();
    let dir = folder("voice-takes");
    // One microphone, on the first input of two.
    let first = record(&dir, &[0.5, 0.001]).unwrap();
    assert_eq!(first, dir.join("Voice-over 1.wav"));
    let file = decode::probe(&first).unwrap();
    assert!(!file.has_video && file.has_audio);
    assert_eq!(file.duration, Time::from_secs_f64(1.0));
    assert!((peak(&first) - 0.5).abs() < 0.001, "as loud as it was spoken");
    // Two of the same voice are no louder than one.
    let second = record(&dir, &[0.4, 0.4]).unwrap();
    assert_eq!(second, dir.join("Voice-over 2.wav"));
    assert!((peak(&second) - 0.4).abs() < 0.001);
    // Louder than a file can hold is cut off, not wrapped round.
    assert!(peak(&record(&dir, &[1.5]).unwrap()) <= 1.0);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 3, "nothing else is left behind");
}

#[test]
fn silence_and_takes_given_up_leave_no_file() {
    let dir = folder("voice-silence");
    assert_eq!(record(&dir, &[0.0, 0.0]), None);
    let mut given_up = Take::start(&dir, RATE, 1).unwrap();
    given_up.write(&tone(&[0.5])).unwrap();
    drop(given_up);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
}

#[test]
fn the_lead_is_what_came_before_the_timeline_was_heard() {
    let first = Instant::now();
    let after = |ms| first + Duration::from_millis(ms);
    let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-9, "{a} isn't {b}");
    // 2 s in, 11.8 s of the timeline was heard: it started 200 ms in.
    near(lead(first, after(50), Some((after(2000), 11.8)), 10.0), 0.2);
    // Nothing played, as at the end of the timeline.
    near(lead(first, after(50), None, 10.0), 0.05);
    // The microphone was slow to start.
    near(lead(after(300), after(50), Some((after(2050), 12.0)), 10.0), -0.25);
}

fn file(name: &str, secs: f64, video: bool) -> Probe {
    Probe {
        path: PathBuf::from(format!("/media/{name}")),
        duration: Time::from_secs_f64(secs),
        has_video: video,
        has_audio: true,
        width: 1280,
        height: 720,
        fps: 25.0,
        still: false,
        aspect: 1280.0 / 720.0,
    }
}

fn sound(s: &Session) -> Vec<&Track> {
    s.project().tracks.iter().filter(|t| t.kind == TrackKind::Audio).collect()
}

fn session() -> Session {
    let mut s = Session::default();
    s.import(&[file("talk.mp4", 20.0, true)]).unwrap();
    s
}

/// When the clip's file, `at` seconds in, is heard on the timeline.
fn heard_at(s: &Session, clip: ClipId, at: f64) -> f64 {
    let (_, c) = s.project().clip(clip).unwrap();
    (c.start - c.source_in).as_secs_f64() + at
}

#[test]
fn a_take_goes_where_it_was_spoken() {
    let mut s = session();
    let clip = s.add_take(&file("one.wav", 3.13, false), 4.0, 0.123).unwrap();
    s.project().validate().unwrap();
    let (track, c) = s.project().clip(clip).unwrap();
    assert_eq!(track.id, sound(&s)[0].id);
    assert_eq!((c.start, c.source_in), (Time::from_secs_f64(4.0), Time::from_secs_f64(0.123)));
    // Whole frames of what was recorded.
    assert_eq!(c.duration, Time::from_secs_f64(3.0));
    // One step, file and all.
    assert_eq!(s.undo().as_deref(), Some("Record Voice-over"));
    assert_eq!(s.project().media.len(), 1);
}

#[test]
fn the_sound_stays_in_place_when_the_clip_starts_on_a_frame() {
    let mut s = session();
    let between = s.add_take(&file("one.wav", 3.0, false), 4.013, 0.1).unwrap();
    assert!((heard_at(&s, between, 0.1) - 4.013).abs() < 1e-6);
    // The microphone started after the timeline did.
    let late = s.add_take(&file("two.wav", 3.0, false), 10.0, -0.25).unwrap();
    assert!((heard_at(&s, late, 0.0) - 10.25).abs() < 1e-6);
    let (_, c) = s.project().clip(late).unwrap();
    assert!(c.source_in >= Time::ZERO && c.start == Time::from_secs_f64(10.28));
    s.project().validate().unwrap();
}

#[test]
fn takes_go_beside_what_is_there_and_never_over_it() {
    let mut s = session();
    let take = |s: &mut Session, name: &str, at: f64| s.add_take(&file(name, 3.0, false), at, 0.0).unwrap();
    take(&mut s, "one.wav", 4.0);
    take(&mut s, "after.wav", 7.0);
    assert_eq!(sound(&s).len(), 1);
    take(&mut s, "again.wav", 5.0);
    assert_eq!(sound(&s).iter().map(|t| t.clips.len()).collect::<Vec<_>>(), [2, 1]);
    assert_eq!(sound(&s)[1].name, "A2");
    // Not where it wouldn't be heard, and past the end of the video is fine.
    for t in sound(&s).iter().map(|t| t.id).collect::<Vec<_>>() {
        s.edit(&Edit::SetTrack { track: t, name: None, muted: Some(true), hidden: None, locked: None, duck: None }).unwrap();
    }
    take(&mut s, "end.wav", 19.0);
    assert_eq!(sound(&s).len(), 3);
    assert_eq!(s.project().duration(), Time::from_secs_f64(22.0));
}

#[test]
fn a_take_with_nothing_after_the_start_is_refused() {
    let mut s = session();
    assert!(s.add_take(&file("short.wav", 0.12, false), 4.0, 0.1).is_err());
    assert!(s.add_take(&file("nan.wav", 3.0, false), f64::NAN, 0.0).is_err());
    assert_eq!(s.project().media.len(), 1);
}
