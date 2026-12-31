//! Headless tests of recording the screen: the file it becomes, the pointer's
//! file, and where both go. The screen itself isn't recorded.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use ffmpeg_next::format::Pixel;
use ffmpeg_next::frame;
use montague_lib::preview::audio::AudioDecoder;
use montague_lib::preview::decode::{self, Media, SeekResult};
use montague_lib::project::session::{Probe, Session};
use montague_lib::project::{Rate, Time, TrackKind};
use montague_lib::proxy::{Proxies, Status};
use montague_lib::screen::movie::{Movie, SAMPLE_RATE};
use montague_lib::screen::pointer::{self, Area, Button, Log, Moment};

fn folder(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A flat grey picture.
fn grey(movie: &Movie, (width, height): (u32, u32), light: u8) -> frame::Video {
    let mut f = frame::Video::new(movie.format(), width, height);
    f.data_mut(0).fill(light);
    for plane in 1..f.planes() {
        f.data_mut(plane).fill(128);
    }
    f
}

/// How light the picture is at `t`.
fn light(media: &mut Media, t: f64) -> u8 {
    let Ok(SeekResult::Exact(d)) = media.seek(t) else { panic!("nothing at {t}") };
    assert!(matches!(d.frame.format(), Pixel::YUV420P | Pixel::NV12));
    d.frame.data(0)[d.frame.stride(0) * 20 + 20]
}

fn near(a: u8, b: u8) {
    assert!(a.abs_diff(b) <= 4, "{a} isn't {b}");
}

const SIZE: (u32, u32) = (320, 200);

#[test]
fn uneven_pictures_become_an_even_file() {
    decode::init().unwrap();
    let path = folder("screen-even").join("Screen 1.mp4");
    let mut movie = Movie::start(&path, SIZE.0, SIZE.1, false).unwrap();
    for (at, shade) in [(-0.5, 40), (-0.1, 60), (1.0, 100), (4.5, 180), (4.52, 220)] {
        let f = grey(&movie, SIZE, shade);
        movie.picture(at, f).unwrap();
    }
    assert_eq!(movie.finish(6.0).unwrap(), Some(6.0));

    let file = decode::probe(&path).unwrap();
    assert_eq!((file.width, file.height, file.fps), (320, 200, 60.0));
    assert_eq!(file.duration, Time::from_secs_f64(6.0));
    let (mut media, _) = Media::open(&path).unwrap();
    // It starts with what was there, and each stays until the next.
    for (t, shade) in [(0.0, 60), (0.99, 60), (1.0, 100), (3.0, 100), (4.49, 100), (4.503, 180), (4.52, 220), (5.98, 220), (0.5, 60)] {
        near(light(&mut media, t), shade);
    }
    let (mut media, _) = Media::open(&path).unwrap();
    let mut times = Vec::new();
    while let Some(d) = media.next_frame().unwrap() {
        times.push(d.time);
    }
    assert_eq!(times.len(), 360);
    assert!(times.windows(2).all(|w| (w[1] - w[0] - 1.0 / 60.0).abs() < 1e-4));
}

/// Not a test of anything but this machine: whether it writes a whole screen
/// that never stops moving as fast as it comes in.
#[test]
#[ignore = "a measurement"]
fn how_fast_a_screen_is_written() {
    decode::init().unwrap();
    let size = (3024, 1964);
    let path = folder("screen-speed").join("Screen 1.mp4");
    let mut movie = Movie::start(&path, size.0, size.1, true).unwrap();
    // Fine detail, somewhere else in each picture, as when scrolling.
    let stripes = |shift: usize| {
        let mut f = grey(&movie, size, 0);
        let stride = f.stride(0);
        for (y, row) in f.data_mut(0).chunks_mut(stride).enumerate() {
            for (x, v) in row.iter_mut().enumerate() {
                *v = if (((x / 3) ^ ((y + shift) / 5)) * 2_654_435_761).is_multiple_of(4) { 40 } else { 230 };
            }
        }
        f
    };
    let pictures: Vec<_> = (0..12).map(|i| stripes(i * 7)).collect();
    let started = std::time::Instant::now();
    for i in 0..600 {
        let mut f = frame::Video::new(movie.format(), size.0, size.1);
        for plane in 0..f.planes() {
            f.data_mut(plane).copy_from_slice(pictures[i % 12].data(plane));
        }
        movie.picture(i as f64 / 60.0, f).unwrap();
        movie.sound(i as f64 / 60.0, &beep(1.0 / 60.0)).unwrap();
    }
    movie.finish(10.0).unwrap();
    let took = started.elapsed().as_secs_f64();
    eprintln!("10 s written in {took:.1} s, {} MB", std::fs::metadata(&path).unwrap().len() / 1_000_000);
}

/// A beep of `secs`, left and right.
fn beep(secs: f64) -> Vec<f32> {
    (0..(secs * f64::from(SAMPLE_RATE)) as usize).flat_map(|i| [(i as f32 * 0.1).sin() * 0.5; 2]).collect()
}

/// The parts of the sound that aren't silent, seconds.
fn heard(path: &Path) -> Vec<(f64, f64)> {
    let (mut sound, _) = AudioDecoder::open_aligned(path, SAMPLE_RATE, 1).unwrap().unwrap();
    let mut samples = Vec::new();
    while sound.read(&mut samples).unwrap() {}
    let step = SAMPLE_RATE as usize / 100;
    let loud: Vec<bool> = samples.chunks(step).map(|c| c.iter().any(|s| s.abs() > 0.1)).collect();
    let mut parts: Vec<(f64, f64)> = Vec::new();
    for (i, _) in loud.iter().enumerate().filter(|(_, l)| **l) {
        let (from, to) = (i as f64 / 100.0, (i + 1) as f64 / 100.0);
        match parts.last_mut() {
            Some(last) if from - last.1 < 0.015 => last.1 = to,
            _ => parts.push((from, to)),
        }
    }
    parts
}

#[test]
fn sound_stays_where_it_was_heard() {
    decode::init().unwrap();
    let path = folder("screen-sound").join("Screen 1.mp4");
    let mut movie = Movie::start(&path, SIZE.0, SIZE.1, true).unwrap();
    let f = grey(&movie, SIZE, 100);
    movie.picture(-1.0, f).unwrap();
    // Half of the first beep is from before the recording. The second comes
    // in pieces whose times waver, and nothing at all is heard between.
    movie.sound(-0.5, &beep(1.0)).unwrap();
    movie.fill(3.0).unwrap();
    for (i, off) in [0.0, 0.004, -0.004, 0.01, 0.0].into_iter().enumerate() {
        movie.sound(3.0 + i as f64 * 0.1 + off, &beep(0.1)).unwrap();
    }
    movie.finish(5.0).unwrap();

    let file = decode::probe(&path).unwrap();
    assert!(file.has_audio);
    assert_eq!(file.duration, Time::from_secs_f64(5.0));
    let parts = heard(&path);
    assert_eq!(parts.len(), 2, "{parts:?}");
    for ((from, to), (f, t)) in parts.into_iter().zip([(0.0, 0.5), (3.0, 3.5)]) {
        assert!((from - f).abs() < 0.03 && (to - t).abs() < 0.03, "{from} to {to} isn't {f} to {t}");
    }
}

#[test]
fn a_recording_that_was_never_finished_can_be_opened() {
    decode::init().unwrap();
    let dir = folder("screen-crash");
    let path = dir.join("Screen 1.mp4");
    let mut movie = Movie::start(&path, SIZE.0, SIZE.1, true).unwrap();
    for i in 0..100 {
        let f = grey(&movie, SIZE, 60 + i);
        movie.picture(f64::from(i) * 0.1, f).unwrap();
        movie.sound(f64::from(i) * 0.1, &beep(0.1)).unwrap();
    }
    // As a crash leaves it.
    let left = dir.join("left.mp4");
    std::fs::copy(&path, &left).unwrap();
    let file = decode::probe(&left).unwrap();
    assert!(file.duration > Time::from_secs_f64(7.0), "only {:?} is left", file.duration);
    let (mut media, _) = Media::open(&left).unwrap();
    near(light(&mut media, 5.05), 110);
}

fn moment(t: f64, x: f64, click: Option<Button>) -> Moment {
    Moment { t, x, y: 0.5, click, shape: None }
}

#[test]
fn the_pointer_is_noted_when_it_moves_or_clicks() {
    let dir = folder("screen-pointer");
    let path = pointer::beside(&dir.join("Screen 1.mp4"));
    assert_eq!(path, dir.join("Screen 1.pointer.jsonl"));
    let mut log = Log::start(&path, 320, 200, None).unwrap();
    log.at(0.0, (0.1, 0.5), &[], None).unwrap();
    log.at(0.1, (0.1, 0.5), &[], None).unwrap();
    log.at(0.2, (0.2, 0.5), &[], None).unwrap();
    log.at(0.3, (0.2, 0.5), &[Button::Left], None).unwrap();
    log.at(0.4, (1.5, 0.5), &[Button::Right], None).unwrap();
    drop(log);
    let all = [moment(0.0, 0.1, None), moment(0.2, 0.2, None), moment(0.3, 0.2, Some(Button::Left)), moment(0.4, 1.5, None), moment(0.4, 1.5, Some(Button::Right))];
    assert_eq!(pointer::read(&path).unwrap(), all);
    // A crash cut the last line short.
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, &text[..text.len() - 10]).unwrap();
    assert_eq!(pointer::read(&path).unwrap(), all[..4]);
    assert!(Log::start(&path, 320, 200, None).is_err(), "it never writes over one");
}

#[test]
fn places_follow_the_window() {
    // A window at (100, 50), 800 by 500, in the left half of the picture.
    let area = Area { screen: [100.0, 50.0, 800.0, 500.0], picture: [0.0, 0.0, 0.5, 1.0] };
    assert_eq!(area.place((500.0, 300.0)), Some((0.25, 0.5)));
    assert_eq!(area.place((100.0, 550.0)), Some((0.0, 1.0)));
    assert_eq!(area.place((-700.0, 50.0)), Some((-0.5, 0.0)));
    assert_eq!(Area { screen: [0.0; 4], ..area }.place((1.0, 1.0)), None);
}

#[test]
fn reaching_for_stop_is_found() {
    let click = |t| moment(t, 0.5, Some(Button::Left));
    let moves = |from: f64, to: f64| (0..).map(move |i| from + f64::from(i) * 0.05).take_while(move |t| *t < to).map(|t| moment(t, t, None));
    // A click, a rest, then across to Stop.
    let mut all: Vec<Moment> = moves(5.0, 6.0).collect();
    all.push(click(6.0));
    all.extend(moves(8.0, 8.9));
    all.push(click(8.95));
    assert_eq!(pointer::set_off(&all, 9.0), 8.0);
    // Straight from the last click.
    let mut all = vec![click(6.0)];
    all.extend(moves(6.05, 7.0));
    assert!((pointer::set_off(&all, 7.0) - 6.05).abs() < 1e-9);
    // Not all of a long wander, and nothing when it didn't move.
    let all: Vec<Moment> = moves(0.0, 20.0).collect();
    assert!((16.0..16.1).contains(&pointer::set_off(&all, 20.0)));
    assert_eq!(pointer::set_off(&[click(1.0)], 9.0), 9.0);
    assert_eq!(pointer::set_off(&[], 9.0), 9.0);
}

fn file(name: &str, secs: f64, video: bool) -> Probe {
    Probe {
        path: PathBuf::from(format!("/media/{name}")),
        duration: Time::from_secs_f64(secs),
        has_video: video,
        has_audio: true,
        width: 3024,
        height: 1964,
        fps: 60.0,
        still: false,
        aspect: 3024.0 / 1964.0,
    }
}

#[test]
fn a_recording_goes_at_the_end_with_its_voice() {
    let mut s = Session::default();
    let size = |s: &Session| (s.project().settings.width, s.project().settings.height);
    let before = size(&s);
    s.add_recording(&file("Screen 1.mp4", 10.0, true), Some(&file("Screen 1 voice.wav", 9.9, false)), 8.51, &[]).unwrap();
    s.project().validate().unwrap();
    // The first one sets the frame rate, and not the size.
    assert_eq!((size(&s), s.project().settings.rate), (before, Rate { num: 60, den: 1 }));
    let clips = |s: &Session, kind| -> Vec<(f64, f64)> { s.project().tracks.iter().filter(|t| t.kind == kind).flat_map(|t| &t.clips).map(|c| (c.start.as_secs_f64(), c.duration.as_secs_f64())).collect() };
    let near = |a: Vec<(f64, f64)>, b: &[(f64, f64)]| assert!(a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6), "{a:?} isn't {b:?}");
    near(clips(&s, TrackKind::Video), &[(0.0, 8.5)]);
    near(clips(&s, TrackKind::Audio), &[(0.0, 8.5)]);
    // The files go on, so the end can be pulled back.
    assert!(s.project().media.values().all(|m| m.duration > Time::from_secs_f64(9.0)));

    // The next follows, and its voice has room beside a longer sound.
    s.add_take(&file("long.wav", 30.0, false), 9.0, 0.0).unwrap();
    s.add_recording(&file("Screen 2.mp4", 4.0, true), Some(&file("Screen 2 voice.wav", 4.0, false)), 4.0, &[]).unwrap();
    s.project().validate().unwrap();
    near(clips(&s, TrackKind::Video), &[(0.0, 8.5), (8.5, 4.0)]);
    near(clips(&s, TrackKind::Audio), &[(0.0, 8.5), (9.0, 30.0), (8.5, 4.0)]);
    // One step, files and all.
    assert_eq!(s.undo().as_deref(), Some("Record Screen"));
    assert_eq!(s.project().media.len(), 3);
    assert!(s.add_recording(&file("Screen 3.mp4", 4.0, true), None, 0.001, &[]).is_err());
}

#[test]
fn recordings_are_previewed_as_they_are() {
    decode::init().unwrap();
    let dir = folder("screen-proxy");
    let path = dir.join("Screen 1.mp4");
    let mut movie = Movie::start(&path, 960, 600, false).unwrap();
    let f = grey(&movie, (960, 600), 100);
    movie.picture(0.0, f).unwrap();
    movie.finish(0.5).unwrap();
    let status = |name: &str| {
        let (tx, rx) = mpsc::channel();
        let proxies = Proxies::start(dir.join(name), move |e| tx.send(e.status).unwrap());
        proxies.request(&path);
        let last = std::iter::from_fn(|| rx.recv_timeout(Duration::from_secs(30)).ok()).find(|s| !matches!(s, Status::Queued | Status::Building { .. }));
        proxies.stop();
        last.unwrap()
    };
    assert_eq!(status("without"), Status::Ready, "any other file this size has one");
    drop(Log::start(&pointer::beside(&path), 960, 600, None).unwrap());
    assert_eq!(status("with"), Status::NotNeeded);
}
