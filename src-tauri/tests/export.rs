//! Headless tests of export: the file has the timeline's frames, size and
//! sound, and a cancelled export leaves nothing behind. Footage is generated
//! with the `ffmpeg` CLI; the tests are skipped when it isn't installed.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, OnceLock};

use montague_lib::export::{ExportError, Format, Options, Quality, export};
use montague_lib::preview::audio::AudioDecoder;
use montague_lib::preview::decode;
use montague_lib::preview::frames::FrameSource;
use montague_lib::project::{Clip, ClipId, Op, Project, Rate, Settings, Time, TrackKind, edit};

const RATE: u32 = 48_000;

fn ffmpeg_available() -> bool {
    Command::new("ffmpeg").arg("-version").output().is_ok_and(|o| o.status.success())
}

fn dir() -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("montague-export-tests-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// 4 s of 320×240 at 30 fps, long GOP, silent until 2 s and then a tone.
fn source() -> PathBuf {
    static CLIP: OnceLock<PathBuf> = OnceLock::new();
    CLIP.get_or_init(|| {
        let path = dir().join("source.mp4");
        let status = Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-y"])
            .args(["-f", "lavfi", "-i", "testsrc=size=320x240:rate=30"])
            .args(["-f", "lavfi", "-i", "aevalsrc=if(gte(t\\,2)\\,0.8*sin(2*PI*440*t)\\,0):s=48000", "-t", "4"])
            .args(["-c:v", "libx264", "-preset", "ultrafast", "-g", "60", "-bf", "2", "-pix_fmt", "yuv420p", "-c:a", "aac"])
            .arg(&path)
            .status()
            .expect("run ffmpeg");
        assert!(status.success());
        path
    })
    .clone()
}

fn secs(s: f64) -> Time {
    Time::from_secs_f64(s)
}

/// A 640×240 timeline (wider than the 4:3 footage) at 30 fps: a silent
/// second, half a second of tone, a half-second gap, then silence again.
fn project(path: &Path) -> Project {
    decode::init().unwrap();
    let (_, info) = decode::Media::open(path).unwrap();
    let mut p = Project::default();
    let settings = Settings { width: 640, height: 240, rate: Rate { num: 30, den: 1 }, ..Settings::default() };
    p.apply(Op::SetSettings { settings }).unwrap();
    let op = edit::add_media(&p, path.to_path_buf(), secs(info.duration), true, true);
    let Op::AddMedia { media: ref m } = op else { unreachable!() };
    let media = m.id;
    p.apply(op).unwrap();
    let op = edit::add_track(&p, TrackKind::Video, "V1", 0);
    let Op::AddTrack { track: ref t, .. } = op else { unreachable!() };
    let track = t.id;
    p.apply(op).unwrap();
    for (start, source_in, duration) in [(0.0, 1.0, 1.0), (1.0, 3.0, 0.5), (2.0, 0.5, 0.5)] {
        let clip =
            Clip { id: ClipId(p.new_id()), media, start: secs(start), source_in: secs(source_in), duration: secs(duration), sound: true, level: Default::default(), placement: Default::default(), grade: Default::default(), cut_out: None, zooms: Vec::new(), mount: None, cursor: Default::default(), title: None, card: None, scene: None, enter: None, exit: None, speed: Default::default(), keys: Default::default(), spoken: None, cue: None };
        p.apply(Op::AddClip { track, clip }).unwrap();
    }
    p
}

/// A short's timeline exports in its own shape and length, and the full
/// video's as if there were no shorts.
#[test]
fn each_timeline_exports_on_its_own() {
    use montague_lib::project::session::{Edit, Probe, Session};
    if !ffmpeg_available() {
        return;
    }
    decode::init().unwrap();
    let path = source();
    let file = decode::probe(&path).unwrap();
    let probe = || Probe { ..file.clone() };
    let mut s = Session::default();
    s.import(&[probe()]).unwrap();
    let alone = s.project().clone();
    s.edit(&Edit::AddShort { name: None }).unwrap();
    s.edit(&Edit::SetFormat { width: 180, height: 320, rate: Rate { num: 30, den: 1 } }).unwrap();
    s.import(&[probe()]).unwrap();
    let clip = s.project().tracks[0].clips[0].id;
    s.edit(&Edit::Trim { clip, edge: edit::Edge::End, to: 1.0 }).unwrap();

    let make = |name: &str, p: &Project| {
        let out = dir().join(name);
        export(Arc::new(p.clone()), &out, &Options::default(), &mut |_| true).unwrap();
        out
    };
    let short = make("a-short.mp4", s.project());
    let (_, info) = decode::Media::open(&short).unwrap();
    assert_eq!((info.width, info.height), (180, 320));
    assert!((info.duration - 1.0).abs() < 0.1, "{}", info.duration);

    s.open_timeline(None).unwrap();
    assert!(s.project().shorts.len() == 1);
    let mut full = s.project().clone();
    full.shorts.clear();
    assert!(full == alone, "the full video is as it was");

    // Compared as pictures: encoding the same thing twice needn't give the
    // same bytes everywhere.
    let shown = |path: &Path| {
        let (mut frames, _) = FrameSource::open(path).unwrap();
        let mut shown = vec![frames.seek(0.0).unwrap().unwrap().frame];
        while let Some(f) = frames.next(None).unwrap() {
            shown.push(f);
        }
        shown
    };
    let with = shown(&make("with-a-short.mp4", s.project()));
    let without = shown(&make("without.mp4", &alone));
    assert_eq!((with.len(), without.len()), (120, 120));
    for (i, (a, b)) in with.iter().zip(&without).enumerate() {
        for (a, b) in a.planes.iter().zip(&b.planes) {
            assert_eq!((a.width, a.height), (b.width, b.height));
            let mut off = 0u64;
            for row in 0..a.height as usize {
                let line = |p: &montague_lib::preview::Plane| p.data[row * p.stride as usize..][..p.width as usize].to_vec();
                off += line(a).iter().zip(line(b)).map(|(a, b)| u64::from(a.abs_diff(b))).sum::<u64>();
            }
            let mean = off as f64 / f64::from(a.width * a.height);
            assert!(mean < 1.0, "frame {i} is off by {mean} on average");
        }
    }
}

/// Mean luma of a column band, for telling black bars from picture.
fn luma(frame: &montague_lib::preview::VideoFrame, x0: u32, x1: u32) -> f64 {
    let y = &frame.planes[0];
    let mut sum = 0u64;
    let mut n = 0u64;
    for row in 0..y.height {
        for x in x0..x1 {
            sum += u64::from(y.data[(row * y.stride + x) as usize]);
            n += 1;
        }
    }
    sum as f64 / n as f64
}

#[test]
fn export_writes_the_timeline_picture_and_sound() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let out = dir().join("timeline.mp4");
    let _ = std::fs::remove_file(&out);
    let mut last = 0.0;
    let exported = export(Arc::new(project(&source())), &out, &Options::default(), &mut |f| {
        assert!(f >= last, "progress goes forward");
        last = f;
        true
    })
    .unwrap();
    assert_eq!((exported.frames, exported.width, exported.height), (75, 640, 240));
    assert!((last - 1.0).abs() < 1e-9);
    assert!(!dir().join(".timeline.mp4.part").exists(), "the partial file is renamed");

    let (mut frames, info) = FrameSource::open(&out).unwrap();
    assert_eq!((info.width, info.height), (640, 240));
    assert!((info.duration - 2.5).abs() < 0.05, "duration {}", info.duration);
    let mut shown = vec![frames.seek(0.0).unwrap().unwrap().frame];
    while let Some(f) = frames.next(None).unwrap() {
        shown.push(f);
    }
    assert_eq!(shown.len(), 75, "one output frame per timeline frame");
    // 4:3 footage in a 640×240 frame: 320 wide in the middle, black bars.
    let first = &shown[0];
    assert!(luma(first, 0, 150) < 20.0, "left bar is black: {}", luma(first, 0, 150));
    assert!(luma(first, 490, 640) < 20.0, "right bar is black");
    assert!(luma(first, 200, 440) > 40.0, "the picture is in the middle");
    // The gap (1.5–2 s) is black all over.
    assert!(luma(&shown[50], 0, 640) < 20.0, "gap frame is black");
    assert!(luma(&shown[65], 200, 440) > 40.0, "picture again after the gap");

    let (mut sound, _) = AudioDecoder::open_aligned(&out, RATE, 2).unwrap().expect("the file has sound");
    let mut mix = Vec::new();
    while sound.read(&mut mix).unwrap() {}
    let peak = |a: f64, b: f64| {
        let (i, j) = ((a * f64::from(RATE)) as usize * 2, (b * f64::from(RATE)) as usize * 2);
        mix[i.min(mix.len())..j.min(mix.len())].iter().fold(0.0f32, |m, s| m.max(s.abs()))
    };
    assert!(peak(0.1, 0.9) < 0.05, "first clip is silent: {}", peak(0.1, 0.9));
    assert!(peak(1.1, 1.4) > 0.4, "tone in the second clip: {}", peak(1.1, 1.4));
    assert!(peak(1.6, 1.9) < 0.05, "gap is silent");
    assert!((mix.len() as f64 / 2.0 / f64::from(RATE) - 2.5).abs() < 0.05, "sound lasts as long as the picture");
}

#[test]
fn a_cancelled_export_leaves_nothing_behind() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let out = dir().join("cancelled.mp4");
    let _ = std::fs::remove_file(&out);
    let mut calls = 0;
    let err = export(Arc::new(project(&source())), &out, &Options::default(), &mut |_| {
        calls += 1;
        calls < 10
    })
    .unwrap_err();
    assert!(matches!(err, ExportError::Cancelled), "{err}");
    assert!(!out.exists());
    assert!(!dir().join(".cancelled.mp4.part").exists());
}

#[test]
fn an_empty_timeline_is_refused() {
    let out = dir().join("empty.mp4");
    let err = export(Arc::new(Project::default()), &out, &Options::default(), &mut |_| true).unwrap_err();
    assert!(matches!(err, ExportError::Empty), "{err}");
    assert!(!out.exists());
}

#[test]
fn an_export_never_replaces_a_source() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let source = source();
    let before = std::fs::metadata(&source).unwrap().len();
    // The same file by another spelling of its path.
    let out = source.parent().unwrap().join(".").join(source.file_name().unwrap());
    let err = export(Arc::new(project(&source)), &out, &Options::default(), &mut |_| true).unwrap_err();
    assert!(matches!(err, ExportError::WouldOverwriteSource(_)), "{err}");
    assert_eq!(std::fs::metadata(&source).unwrap().len(), before);
}

/// The middle pixel of `path`'s first frame as RGB, decoded by the FFmpeg CLI
/// with the file's own colour matrix.
fn middle_rgb(path: &Path, width: usize, height: usize) -> [i32; 3] {
    let out = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-i"])
        .arg(path)
        .args(["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
        .output()
        .expect("run ffmpeg");
    assert!(out.status.success());
    let i = (height / 2 * width + width / 2) * 3;
    [i32::from(out.stdout[i]), i32::from(out.stdout[i + 1]), i32::from(out.stdout[i + 2])]
}

#[test]
fn an_sd_source_keeps_its_colours_in_the_bt709_export() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    decode::init().unwrap();
    // A saturated orange, SD and untagged, so it is read as BT.601.
    let sd = dir().join("orange-sd.mp4");
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(["-f", "lavfi", "-i", "color=c=0xE06010:size=320x240:rate=30", "-t", "0.5"])
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-qp", "0", "-pix_fmt", "yuv420p"])
        .arg(&sd)
        .status()
        .expect("run ffmpeg");
    assert!(status.success());

    let (_, info) = decode::Media::open(&sd).unwrap();
    let mut p = Project::default();
    let settings = Settings { width: 320, height: 240, rate: Rate { num: 30, den: 1 }, ..Settings::default() };
    p.apply(Op::SetSettings { settings }).unwrap();
    let op = edit::add_media(&p, sd.clone(), secs(info.duration), true, false);
    let Op::AddMedia { media: ref m } = op else { unreachable!() };
    let media = m.id;
    p.apply(op).unwrap();
    let op = edit::add_track(&p, TrackKind::Video, "V1", 0);
    let Op::AddTrack { track: ref t, .. } = op else { unreachable!() };
    let track = t.id;
    p.apply(op).unwrap();
    let clip = Clip { id: ClipId(p.new_id()), media, start: Time::ZERO, source_in: Time::ZERO, duration: secs(0.3), sound: true, level: Default::default(), placement: Default::default(), grade: Default::default(), cut_out: None, zooms: Vec::new(), mount: None, cursor: Default::default(), title: None, card: None, scene: None, enter: None, exit: None, speed: Default::default(), keys: Default::default(), spoken: None, cue: None };
    p.apply(Op::AddClip { track, clip }).unwrap();

    let out = dir().join("orange-export.mp4");
    export(Arc::new(p), &out, &Options::default(), &mut |_| true).unwrap();
    let (before, after) = (middle_rgb(&sd, 320, 240), middle_rgb(&out, 320, 240));
    for (a, b) in before.iter().zip(&after) {
        assert!((a - b).abs() <= 6, "{before:?} became {after:?}");
    }
}

/// Makes a one-frame file of a colour with the `ffmpeg` CLI.
fn swatch(name: &str, colour: &str, format: &str) -> PathBuf {
    let path = dir().join(name);
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i"])
        .arg(format!("color={colour}:size=640x240:rate=30,format=rgba"))
        .args(["-frames:v", "1", "-update", "1", "-pix_fmt", format])
        .arg(&path)
        .status()
        .unwrap();
    assert!(status.success());
    path
}

#[test]
fn stills_and_layers_export_as_previewed() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    use montague_lib::project::session::{Edit, PlacementChange, Session};
    // Colours as stored by three kinds of image, laid over each other.
    let orange = decode::probe(&swatch("orange.png", "0xff8000", "rgb24")).unwrap();
    let teal = decode::probe(&swatch("teal.jpg", "0x008080", "yuvj444p")).unwrap();
    let glass = decode::probe(&swatch("glass.png", "0xffffff@0.5", "rgba")).unwrap();
    for probe in [&orange, &teal, &glass] {
        assert!(probe.still && probe.has_video && !probe.has_audio);
        assert_eq!((probe.width, probe.height, probe.duration), (640, 240, secs(5.0)));
    }
    let mut s = Session::default();
    s.import(&[orange]).unwrap();
    assert_eq!((s.project().settings.width, s.project().settings.height), (1920, 1080), "a still doesn't set the size");
    s.import_on_top(&[teal], 0.0).unwrap();
    s.import_on_top(&[glass], 0.0).unwrap();
    assert_eq!(s.project().tracks.iter().filter(|t| t.kind == TrackKind::Video).count(), 3);
    let clips: Vec<ClipId> = s.project().tracks.iter().filter_map(|t| t.clips.first()).map(|c| c.id).collect();
    let place = |x: f64| PlacementChange { x: Some(x), scale: Some(0.5), ..Default::default() };
    s.edit(&Edit::Place { clips: vec![clips[1]], change: place(-0.25), reset: false, at: None }).unwrap();
    s.edit(&Edit::Place { clips: vec![clips[0]], change: place(0.25), reset: false, at: None }).unwrap();
    let mut p = s.project().clone();
    p.apply(Op::SetSettings { settings: Settings { width: 640, height: 240, ..p.settings.clone() } }).unwrap();
    for id in clips {
        let (track, clip) = p.clip(id).unwrap();
        let op = Op::SetClip { track: track.id, clip: Clip { duration: secs(0.2), ..clip.clone() } };
        p.apply(op).unwrap();
    }
    let out = dir().join("layers.mp4");
    let exported = export(Arc::new(p), &out, &Options::default(), &mut |_| true).unwrap();
    assert_eq!((exported.frames, exported.width, exported.height), (6, 640, 240));

    // Limited-range BT.709, as the file is tagged.
    let yuv = |r: f64, g: f64, b: f64| {
        let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        [16.0 + 219.0 * y, 128.0 + 224.0 * (b - y) / 1.8556, 128.0 + 224.0 * (r - y) / 1.5748]
    };
    let (mut frames, _) = FrameSource::open(&out).unwrap();
    let frame = frames.seek(0.1).unwrap().unwrap().frame;
    let check = |x: u32, y: u32, want: [f64; 3], what: &str| {
        for (i, plane) in frame.planes.iter().enumerate() {
            let shift = u32::from(i > 0);
            let got = f64::from(plane.data[((y >> shift) * plane.stride + (x >> shift)) as usize]);
            assert!((got - want[i]).abs() <= 3.0, "{what}: plane {i} is {got}, want {:.1}", want[i]);
        }
    };
    check(320, 20, yuv(1.0, 0.502, 0.0), "the orange still");
    check(160, 120, yuv(0.0, 0.502, 0.502), "the teal still, small on the left");
    check(480, 120, yuv(1.0, 0.75, 0.5), "half white over orange on the right");
}

#[test]
fn shades_of_grey_in_images_come_through() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    decode::init().unwrap();
    for format in ["gray", "gray16be", "ya8", "monob", "pal8", "rgb24"] {
        for (colour, want) in [("white", 1.0), ("black", 0.0)] {
            let frame = decode::still(&swatch(&format!("{format}-{colour}.png"), colour, format)).unwrap();
            let y = f64::from(frame.planes[0].data[1000]);
            let got = if frame.full_range { y / 255.0 } else { (y - 16.0) / 219.0 };
            assert!((got - want).abs() < 0.02, "{format} {colour} is {got} (luma {y}, full range {})", frame.full_range);
        }
    }
}

#[test]
fn a_part_of_the_timeline_exports_in_every_format_and_size() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let project = Arc::new(project(&source()));
    // From half way through the silent first clip to the end of the tone.
    let part = Options { from: Some(0.5), to: Some(1.5), short_side: Some(120), quality: Quality::Small, ..Options::default() };
    for format in Format::available() {
        let (ext, picture) = match format {
            Format::H264 | Format::Hevc => ("mp4", true),
            Format::ProRes => ("mov", true),
            Format::M4a => ("m4a", false),
            Format::Mp3 => ("mp3", false),
            Format::Wav => ("wav", false),
        };
        let out = dir().join(format!("part-{format:?}.{ext}"));
        let mut last = 0.0;
        let done = export(project.clone(), &out, &Options { format, ..part.clone() }, &mut |f| {
            last = f;
            true
        })
        .unwrap_or_else(|e| panic!("{format:?}: {e}"));
        assert!((last - 1.0).abs() < 1e-9);
        assert_eq!((done.frames, done.width, done.height), if picture { (30, 320, 120) } else { (0, 0, 0) }, "{format:?}");
        if picture {
            let (mut frames, info) = FrameSource::open(&out).unwrap();
            assert_eq!((info.width, info.height), (320, 120));
            let mut count = u32::from(frames.seek(0.0).unwrap().is_some());
            while frames.next(None).unwrap().is_some() {
                count += 1;
            }
            assert_eq!(count, 30, "{format:?}");
        }
        let (mut sound, _) = AudioDecoder::open_aligned(&out, RATE, 2).unwrap().expect("the file has sound");
        let mut mix = Vec::new();
        while sound.read(&mut mix).unwrap() {}
        let peak = |a: f64, b: f64| {
            let (i, j) = ((a * f64::from(RATE)) as usize * 2, (b * f64::from(RATE)) as usize * 2);
            mix[i..j.min(mix.len())].iter().fold(0.0f32, |m, s| m.max(s.abs()))
        };
        assert!(peak(0.05, 0.4) < 0.05, "{format:?}: silent before the tone: {}", peak(0.05, 0.4));
        assert!((0.4..1.0).contains(&peak(0.6, 0.9)), "{format:?}: the tone: {}", peak(0.6, 0.9));
        assert!((mix.len() as f64 / 2.0 / f64::from(RATE) - 1.0).abs() < 0.06, "{format:?}: {} samples", mix.len() / 2);
    }
}

#[test]
fn an_impossible_range_or_size_is_refused() {
    let mut p = Project::default();
    let op = edit::add_media(&p, "/nowhere.mp4".into(), secs(4.0), true, true);
    let Op::AddMedia { media: ref m } = op else { unreachable!() };
    let media = m.id;
    p.apply(op).unwrap();
    let op = edit::add_track(&p, TrackKind::Video, "V1", 0);
    let Op::AddTrack { track: ref t, .. } = op else { unreachable!() };
    let track = t.id;
    p.apply(op).unwrap();
    p.apply(edit::append(&p, track, media).unwrap()).unwrap();
    let p = Arc::new(p);
    let out = dir().join("refused.mp4");
    let refused = |options: Options| export(p.clone(), &out, &options, &mut |_| true).unwrap_err();
    assert!(matches!(refused(Options { from: Some(3.0), to: Some(2.0), ..Options::default() }), ExportError::EmptyRange));
    assert!(matches!(refused(Options { from: Some(9.0), ..Options::default() }), ExportError::EmptyRange));
    assert!(matches!(refused(Options { from: Some(f64::NAN), to: Some(f64::NAN), ..Options::default() }), ExportError::EmptyRange));
    assert!(matches!(refused(Options { short_side: Some(100_000), ..Options::default() }), ExportError::BadSize(_)));
    let mut p = Project::clone(&p);
    p.settings = Settings { width: 16, height: 8192, ..p.settings };
    let sliver = export(Arc::new(p), &out, &Options { short_side: Some(4320), ..Options::default() }, &mut |_| true).unwrap_err();
    assert!(matches!(sliver, ExportError::BadSize(_)), "{sliver}");
}

#[test]
fn colour_is_exported_and_a_lut_must_be_there() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    use montague_lib::project::session::{Edit, Session};
    use montague_lib::project::{GradeChange, Lut};
    let mut s = Session::default();
    s.import(&[decode::probe(&swatch("grey.png", "0x808080", "rgb24")).unwrap()]).unwrap();
    let clip = s.project().tracks.iter().find_map(|t| t.clips.first()).unwrap().id;
    let lut = dir().join("negative.cube");
    std::fs::write(&lut, "LUT_3D_SIZE 2\n1 1 1\n0 1 1\n1 0 1\n0 0 1\n1 1 0\n0 1 0\n1 0 0\n0 0 0\n").unwrap();
    let change = GradeChange { exposure: Some(1.0), lut: Some(Some(Lut { path: lut.clone(), amount: 1.0 })), ..Default::default() };
    s.edit(&Edit::Grade { clips: vec![clip], change, reset: false, at: None }).unwrap();
    let out = dir().join("graded.mp4");
    let options = Options { to: Some(0.2), ..Default::default() };
    export(Arc::new(s.project().clone()), &out, &options, &mut |_| true).unwrap();
    let (mut frames, _) = FrameSource::open(&out).unwrap();
    let frame = frames.seek(0.1).unwrap().unwrap().frame;
    let middle = &frame.planes[0];
    let y = f64::from(middle.data[(middle.height / 2 * middle.stride + middle.width / 2) as usize]);
    let want = 16.0 + 219.0 * (127.0 / 255.0) * 2f64.powf(1.0 / 2.4);
    assert!((y - want).abs() <= 3.0, "{y}, want {want:.1}");

    std::fs::remove_file(&lut).unwrap();
    std::fs::remove_file(&out).unwrap();
    let missing = export(Arc::new(s.project().clone()), &out, &options, &mut |_| true).unwrap_err().to_string();
    assert!(missing.contains("negative.cube isn't where it was"), "{missing}");
    assert!(!out.exists());
}

#[test]
fn subtitles_go_in_the_picture_or_a_file_beside_it() {
    use montague_lib::export::SubtitlesOut;
    use montague_lib::project::session::{Edit, Session};
    use montague_lib::project::subtitles::NewLine;
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let mut session = Session::default();
    session.import(&[decode::probe(&source()).unwrap()]).unwrap();
    let line = NewLine { start: 0.2, end: 1.2, text: "MMMM\nMMMM".into(), spoken: None };
    session.edit(&Edit::Subtitles { add: vec![line], remove: vec![], ends: vec![], skip: vec![], fresh: false }).unwrap();
    let project = Arc::new(session.project().clone());

    let write = |name: &str, subtitles, from| {
        let out = dir().join(name);
        for old in [out.clone(), out.with_extension("srt")] {
            let _ = std::fs::remove_file(old);
        }
        let options = Options { subtitles, from, to: Some(1.0), ..Options::default() };
        let exported = export(project.clone(), &out, &options, &mut |_| true).unwrap();
        let shown = FrameSource::open(&out).unwrap().0.seek(0.5).unwrap().unwrap().frame;
        (exported, shown)
    };
    let (burned, with) = write("burned.mp4", SubtitlesOut::Picture, None);
    let (off, without) = write("off.mp4", SubtitlesOut::Off, None);
    let (filed, clean) = write("filed.mp4", SubtitlesOut::File, Some(0.4));
    assert_eq!((burned.subtitles, off.subtitles), (None, None));

    // The words are there or they aren't.
    let differ = |a: &montague_lib::preview::VideoFrame, b: &montague_lib::preview::VideoFrame| {
        a.planes[0].data.iter().zip(&b.planes[0].data).filter(|(a, b)| a.abs_diff(**b) > 60).count()
    };
    assert!(differ(&with, &without) > 200, "{}", differ(&with, &without));
    assert_eq!(clean.planes[0].width, without.planes[0].width);

    // From the start of the part that is exported.
    let file = filed.subtitles.unwrap();
    assert_eq!(file, dir().join("filed.srt"));
    assert_eq!(std::fs::read_to_string(file).unwrap(), "1\n00:00:00,000 --> 00:00:00,600\nMMMM\nMMMM\n\n");
    assert!(!dir().join(".filed.srt.part").exists());
}

/// Which word of a line is coloured is the same in every frame of the preview,
/// played or sought, and of the export.
#[test]
fn words_are_coloured_in_the_same_frames_in_the_preview_and_the_export() {
    use montague_lib::preview::renderer::Compositor;
    use montague_lib::preview::timeline_video::TimelineVideo;
    use montague_lib::project::session::{Edit, Session};
    use montague_lib::project::subtitles::NewLine;
    use montague_lib::project::{SaidWord, Spoken, Stretch, TitleChange};
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let mut session = Session::default();
    session.import(&[decode::probe(&source()).unwrap()]).unwrap();
    let media = *session.project().media.keys().next().unwrap();
    // Short enough for the first two to share a row in any font. The second
    // starts within a frame, and the third is on a row below.
    let said = [(0.3, "MMM"), (0.61, "WWW"), (0.9, "MWM")];
    let spoken = Spoken {
        parts: vec![Stretch { media, from: secs(0.3), to: secs(1.2) }],
        words: said.map(|(at, w)| SaidWord { media, at: secs(at), text: w.into() }).to_vec(),
        ..Default::default()
    };
    let line = NewLine { start: 0.2, end: 1.2, text: "MMM WWW\nMWM".into(), spoken: Some(spoken) };
    session.edit(&Edit::Subtitles { add: vec![line], remove: vec![], ends: vec![], skip: vec![], fresh: false }).unwrap();
    let id = session.project().subtitles().unwrap().0.clips[0].id;
    // Solid behind, so that nothing else has the colour.
    let change = TitleChange { background: Some("#000000".parse().unwrap()), size: Some(0.12), ..Default::default() };
    session.edit(&Edit::SetTitle { clips: vec![id], change: Box::new(change) }).unwrap();
    session.edit(&Edit::ColourWords { on: true, words: vec![] }).unwrap();
    let project = Arc::new(session.project().clone());
    let (width, height) = (project.settings.width, project.settings.height);
    let fps = project.settings.rate.fps();

    /// Which word most of the coloured points are on, of a picture this big.
    fn word(points: &[(u32, u32)], width: u32, top: u32) -> Option<usize> {
        let of = |&(x, y): &(u32, u32)| if y >= top { 2 } else { usize::from(x >= width / 2) };
        let mut counts = [0; 3];
        points.iter().for_each(|p| counts[of(p)] += 1);
        let best = (0..3).max_by_key(|&i| counts[i]).unwrap();
        (points.len() > 40).then(|| {
            assert!(counts[best] * 10 > points.len() * 9, "one word at a time: {counts:?}");
            best
        })
    }
    // Between the two rows: the line's middle.
    let row = |height: u32| ((0.5 + session.project().subtitles().unwrap().1.placement.y) * f64::from(height)) as u32;
    let mut compositor = Compositor::new(width, height).unwrap();
    let mut seen = |picture| {
        let image = compositor.draw(picture).unwrap();
        let yellow = |x: u32, y: u32| {
            let i = ((y * image.width + x) * 4) as usize;
            image.data[i + 2] > 200 && image.data[i] < 130 && image.data[i + 1] > 150
        };
        let from = row(height) * 7 / 10;
        let points: Vec<(u32, u32)> = (from..height).flat_map(|y| (0..width).map(move |x| (x, y))).filter(|&(x, y)| yellow(x, y)).collect();
        points
    };
    let out = dir().join("words.mp4");
    let _ = std::fs::remove_file(&out);
    export(project.clone(), &out, &Options::default(), &mut |_| true).unwrap();
    let mut exported = FrameSource::open(&out).unwrap().0;
    let (mut played, mut sought) = (TimelineVideo::new(project.clone()), TimelineVideo::new(project.clone()));
    let mut order = Vec::new();
    for i in 0..(1.4 * fps) as i64 {
        let t = i as f64 / fps;
        // The black box, without the test picture's own colours round it.
        let inside = |p: Vec<(u32, u32)>| {
            let of = title_box(&project, width, height);
            p.into_iter().filter(|&(x, y)| x > of.0 && x < of.2 && y > of.1 && y < of.3).collect::<Vec<_>>()
        };
        let shown = (0.2..1.2).contains(&(t + 1e-6));
        let live = |points| if shown { word(&inside(points), width, row(height)) } else { None };
        let a = live(seen(played.next(None).unwrap().unwrap().picture));
        let b = live(seen(sought.seek(t + 1e-6, &|| false).unwrap().unwrap().picture));
        let frame = exported.seek(t + 1e-6).unwrap().unwrap().frame;
        let u = &frame.planes[1];
        let points = (0..u.height).flat_map(|y| (0..u.width).map(move |x| (x, y))).filter(|&(x, y)| u.data[(y * u.stride + x) as usize] < 85).map(|(x, y)| (x * width / u.width, y * height / u.height)).collect();
        let c = live(points);
        // By the clock: a word counts from the frame it starts in.
        let want = if shown { said.iter().rposition(|(at, _)| *at < t + 1.0 / fps - 1e-6) } else { None };
        assert_eq!((a, b, c), (want, want, want), "frame {i} at {t}: played, sought and exported");
        if order.last() != Some(&want) {
            order.push(want);
        }
    }
    assert_eq!(order, [None, Some(0), Some(1), Some(2), None]);
}

/// Where the words of the first subtitle are, in pixels.
fn title_box(project: &Project, width: u32, height: u32) -> (u32, u32, u32, u32) {
    let line = &project.subtitles().unwrap().0.clips[0];
    let drawn = montague_lib::preview::titles::draw(line.title.as_ref().unwrap(), (width, height), 1.0);
    let alpha = drawn.frame.alpha.as_ref().unwrap();
    let solid = |x: u32, y: u32| alpha.data[(y * alpha.stride + x) as usize] == 255;
    let (w, h) = (alpha.width, alpha.height);
    let (left, right) = ((0..w).find(|&x| solid(x, h / 2)).unwrap(), (0..w).rfind(|&x| solid(x, h / 2)).unwrap());
    let (top, bottom) = ((0..h).find(|&y| solid(w / 2, y)).unwrap(), (0..h).rfind(|&y| solid(w / 2, y)).unwrap());
    let place = |v: u32, size: u32, all: u32, by: f64| ((0.5 + by) * f64::from(all) - f64::from(size) / 2.0) as u32 + v;
    (place(left, w, width, 0.0), place(top, h, height, line.placement.y), place(right, w, width, 0.0), place(bottom, h, height, line.placement.y).min(height))
}

/// Whole pictures in a tall frame have a blurred copy above and below, which
/// doesn't show through them as they fade.
#[test]
fn a_whole_picture_is_over_a_blurred_copy() {
    if !ffmpeg_available() {
        return;
    }
    use montague_lib::preview::renderer::Compositor;
    use montague_lib::preview::timeline_video::TimelineVideo;
    use montague_lib::project::framing::Framing;
    use montague_lib::project::session::{Edit, PlacementChange, Session};
    let orange = decode::probe(&swatch("backed.png", "0xff8000", "rgb24")).unwrap();
    let mut s = Session::default();
    s.import(&[orange]).unwrap();
    s.edit(&Edit::SetFormat { width: 180, height: 320, rate: Rate { num: 30, den: 1 } }).unwrap();
    let clip = s.project().tracks.iter().find_map(|t| t.clips.first()).unwrap().id;
    let see = |s: &Session| {
        let shown = TimelineVideo::new(Arc::new(s.project().clone())).seek(0.5, &|| false).unwrap().unwrap();
        let image = Compositor::new(180, 320).unwrap().draw(shown.picture).unwrap();
        move |y: u32| {
            let i = ((y * image.width + 90) * 4) as usize;
            [image.data[i + 2], image.data[i + 1], image.data[i]]
        }
    };
    let is = |got: [u8; 3], want: [u8; 3], what: &str| assert!(got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 6), "{what}: {got:?}, want {want:?}");
    let before = see(&s);
    is(before(20), [0, 0, 0], "nothing is there yet");
    s.edit(&Edit::Frame { clips: vec![clip], framing: Framing::Whole }).unwrap();
    let whole = see(&s);
    is(whole(160), [255, 128, 0], "the picture");
    is(whole(20), [153, 77, 0], "above it");
    is(whole(300), [153, 77, 0], "below it");
    s.edit(&Edit::Place { clips: vec![clip], change: PlacementChange { opacity: Some(0.5), ..Default::default() }, reset: false, at: None }).unwrap();
    let faded = see(&s);
    is(faded(160), [128, 64, 0], "the picture, half there over black");
    is(faded(20), [77, 38, 0], "its copy, half there");
    s.edit(&Edit::Frame { clips: vec![clip], framing: Framing::CENTRE }).unwrap();
    let filled = see(&s);
    is(filled(20), [128, 64, 0], "filled, there is no copy");
}

#[test]
fn an_export_is_as_loud_as_asked() {
    use montague_lib::export::Loudness;
    use montague_lib::lufs::Meter;
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    // Mostly quiet noise, with claps far above it that have to be kept down.
    // Not much of it is high, as AAC would leave that out.
    let path = dir().join("claps.mkv");
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc=size=320x240:rate=30"])
        .args(["-f", "lavfi", "-i", "aevalsrc=(0.06+0.8*lt(mod(t\\,1)\\,0.01))*(2*random(0)-1):s=48000,lowpass=5000", "-t", "4"])
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-c:a", "pcm_s16le"])
        .arg(&path)
        .status()
        .expect("run ffmpeg");
    assert!(status.success());
    let mut project = project(&path);
    let track = project.tracks[0].id;
    for clip in project.tracks[0].clips.clone() {
        project.apply(Op::RemoveClip { id: clip.id }).unwrap();
    }
    let media = *project.media.keys().next().unwrap();
    let clip = Clip { id: ClipId(project.new_id()), media, start: Time::ZERO, source_in: Time::ZERO, duration: secs(4.0), sound: true, level: Default::default(), placement: Default::default(), grade: Default::default(), cut_out: None, zooms: Vec::new(), mount: None, cursor: Default::default(), title: None, card: None, scene: None, enter: None, exit: None, speed: Default::default(), keys: Default::default(), spoken: None, cue: None };
    project.apply(Op::AddClip { track, clip }).unwrap();
    let project = Arc::new(project);
    let measured = |options: Options, name: &str| {
        let out = dir().join(name);
        let mut last = 0.0;
        export(project.clone(), &out, &options, &mut |f| {
            assert!(f >= last, "progress went back from {last} to {f}");
            last = f;
            true
        })
        .unwrap();
        assert!((last - 1.0).abs() < 1e-9);
        let (mut sound, _) = AudioDecoder::open_aligned(&out, RATE, 2).unwrap().expect("the file has sound");
        let (mut meter, mut mix) = (Meter::new(RATE, 2), Vec::new());
        while sound.read(&mut mix).unwrap() {}
        meter.push(&mix);
        (meter.loudness().unwrap(), 20.0 * meter.peak().log10())
    };
    let wav = |loudness, from| Options { format: Format::Wav, loudness, from, ..Options::default() };
    let (as_mixed, _) = measured(wav(Loudness::AsMixed, None), "as-mixed.wav");
    assert!(as_mixed < -20.0, "{as_mixed}");
    for (loudness, want) in [(Loudness::Online, -14.0), (Loudness::Podcast, -16.0), (Loudness::Tv, -23.0)] {
        for from in [None, Some(1.5)] {
            let (got, peak) = measured(wav(loudness, from), "level.wav");
            assert!((got - want).abs() < 0.5, "{loudness:?} from {from:?}: {got}");
            assert!(peak < -0.9, "{loudness:?} peaks at {peak}");
        }
    }
    let (got, _) = measured(Options { loudness: Loudness::Online, quality: Quality::Small, ..Options::default() }, "level.mp4");
    assert!((got + 14.0).abs() < 0.7, "in a video: {got}");

    // Stopping while it is still listening leaves nothing behind.
    let out = dir().join("stopped.wav");
    assert!(matches!(export(project.clone(), &out, &wav(Loudness::Online, None), &mut |_| false), Err(ExportError::Cancelled)));
    assert!(!out.exists());
}
