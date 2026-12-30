//! Headless tests of titles: what the words look like once drawn, and that
//! they reach the timeline's picture and the export. They use whatever fonts
//! the computer has, so they look at where there is ink, not at its shape.

use std::path::PathBuf;
use std::sync::Arc;

use montague_lib::export::{Options, export};
use montague_lib::index::stills;
use montague_lib::preview::VideoFrame;
use montague_lib::preview::decode::Media;
use montague_lib::preview::renderer::{Compositor, Image};
use montague_lib::preview::timeline_video::TimelineVideo;
use montague_lib::preview::titles::{self, Drawn, Lit};
use montague_lib::project::session::{Edit, PlacementChange, Session};
use montague_lib::project::{Align, Clip, Color, Project, Title, TitleChange, TitleStyle};

const FRAME: (u32, u32) = (1280, 720);

fn title(text: &str) -> Title {
    Title { text: text.into(), ..Default::default() }
}

/// The columns and rows with ink on them: left, top, right, bottom.
fn ink(frame: &VideoFrame) -> Option<(u32, u32, u32, u32)> {
    let a = frame.alpha.as_ref().expect("a title has see-through parts");
    let mut found: Option<(u32, u32, u32, u32)> = None;
    for y in 0..a.height {
        for x in 0..a.width {
            if a.data[(y * a.stride + x) as usize] > 128 {
                let f = found.get_or_insert((x, y, x, y));
                *f = (f.0.min(x), f.1.min(y), f.2.max(x), f.3.max(y));
            }
        }
    }
    found
}

fn draw(title: &Title) -> Drawn {
    titles::draw(title, FRAME, 1.0)
}

#[test]
fn words_are_drawn_inside_their_box_and_aligned_in_it() {
    let across = |align| {
        let d = draw(&Title { align, ..title("Hi") });
        let (left, _, right, _) = ink(&d.frame).expect("ink");
        (f64::from(left), f64::from(d.frame.planes[0].width) - f64::from(right))
    };
    let (left, right) = across(Align::Center);
    assert!((left - right).abs() < 12.0, "centred: {left} and {right} px either side");
    let (left, right) = across(Align::Left);
    assert!(left < 60.0 && right > 800.0, "left: {left} and {right} px either side");
    let (left, right) = across(Align::Right);
    assert!(left > 800.0 && right < 60.0, "right: {left} and {right} px either side");
}

#[test]
fn long_lines_wrap_and_a_second_line_is_smaller() {
    let tall = |t: &Title| {
        let (_, top, _, bottom) = ink(&draw(t).frame).expect("ink");
        bottom - top
    };
    let one = tall(&title("Hills"));
    assert!(tall(&title("Hills and many more hills than could ever fit across one line")) > one * 2, "it wraps");
    assert!(tall(&Title { width: 0.05, ..title("Unbreakable") }) > one * 2, "so does one long word");
    let second = Title { detail: "Hills".into(), ..title("") };
    assert!(tall(&second) < one * 3 / 4, "the second line's letters are smaller");
    assert!(tall(&Title { text: "Hills".into(), ..second }) > one, "and go below the first's");
    assert!(ink(&draw(&title("")).frame).is_none(), "no words, no ink");
}

#[test]
fn a_drawing_with_more_pixels_is_the_same_size_on_screen() {
    let t = Title { shadow: 0.5, ..title("Sharp") };
    let (one, four) = (draw(&t), titles::draw(&t, FRAME, 4.0));
    assert_eq!(one.size, four.size);
    assert_eq!(four.frame.planes[0].width, one.frame.planes[0].width * 4);
    let (a, b) = (ink(&one.frame).unwrap(), ink(&four.frame).unwrap());
    assert!((a.0 * 4).abs_diff(b.0) < 10 && (a.3 * 4).abs_diff(b.3) < 10, "{a:?} and {b:?}");
    // One too large for a GPU is drawn with fewer pixels instead.
    let huge = titles::draw(&Title { size: 1.0, ..title("A\nB\nC\nD\nE") }, (3840, 2160), 4.0);
    assert!(huge.frame.planes[0].width.max(huge.frame.planes[0].height) <= 8192);
}

#[test]
fn a_lit_word_changes_colour_and_nothing_else() {
    let t = Title { outline_width: 0.05, shadow: 0.5, ..title("Hills AVAVA hills\nand fields") };
    let plain = draw(&t);
    let red = Color::new(255, 0, 0, 255);
    let from = t.text.find("AVAVA").unwrap();
    let lit = titles::draw_lit(&t, FRAME, 1.0, Some(&Lit { part: from..from + 5, color: red }));
    assert_eq!((lit.size, lit.inner), (plain.size, plain.inner));
    // Edges can round differently, by a step.
    let (now, was) = (&lit.frame.alpha.as_ref().unwrap().data, &plain.frame.alpha.as_ref().unwrap().data);
    assert_eq!(now.len(), was.len());
    let most = now.iter().zip(was).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
    assert!(most <= 2, "no letter moved, but one point is off by {most}");
    let columns = |frame: &VideoFrame| {
        let v = &frame.planes[2];
        let red: Vec<u32> = (0..v.height).flat_map(|y| (0..v.width).map(move |x| (x, y))).filter(|&(x, y)| v.data[(y * v.stride + x) as usize] > 200).map(|(x, _)| x).collect();
        (red.len(), red.iter().min().copied(), red.iter().max().copied())
    };
    assert_eq!(columns(&plain.frame).0, 0);
    let (count, left, right) = columns(&lit.frame);
    let (first, _, last, _) = ink(&lit.frame).unwrap();
    assert!(count > 500 && left.unwrap() > first + 60 && right.unwrap() + 60 < last, "{count} red from {left:?} to {right:?}, letters from {first} to {last}");
}

/// A session with one title on it, at the start.
fn with_title(style: TitleStyle, change: TitleChange) -> Session {
    let mut session = Session::default();
    session.edit(&Edit::AddTitle { at: 0.0, length: Some(0.4), style, title: Box::new(change), change: PlacementChange::default() }).unwrap();
    session
}

fn only_title(session: &Session) -> &Clip {
    session.project().tracks.iter().flat_map(|t| &t.clips).find(|c| c.title.is_some()).expect("a title")
}

fn composed(project: &Project, t: f64) -> Image {
    let shown = TimelineVideo::new(Arc::new(project.clone())).seek(t, &|| false).unwrap().unwrap();
    Compositor::new(FRAME.0, FRAME.1).expect("a GPU adapter, or a software one").draw(shown.picture).unwrap()
}

/// The pixel at (x, y) as red, green and blue.
fn rgb(image: &Image, x: u32, y: u32) -> [u8; 3] {
    let i = ((y * image.width + x) * 4) as usize;
    [image.data[i + 2], image.data[i + 1], image.data[i]]
}

fn close(a: [u8; 3], b: [u8; 3]) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 4)
}

#[test]
fn a_card_covers_the_frame_in_its_own_colours() {
    let change = TitleChange { background: Some(Color::new(200, 40, 90, 255)), color: Some(Color::new(20, 220, 240, 255)), ..Default::default() };
    let session = with_title(TitleStyle::Card, change);
    let image = composed(session.project(), 0.1);
    for (x, y) in [(0, 0), (1279, 0), (0, 719), (1279, 719)] {
        assert!(close(rgb(&image, x, y), [200, 40, 90]), "corner {x},{y}: {:?}", rgb(&image, x, y));
    }
    let letters = (0..720).flat_map(|y| (0..1280).map(move |x| (x, y))).filter(|&(x, y)| close(rgb(&image, x, y), [20, 220, 240])).count();
    assert!(letters > 500, "{letters} pixels in the letters' colour");
}

#[test]
fn a_lower_third_sits_low_on_the_left() {
    let session = with_title(TitleStyle::LowerThird, TitleChange::default());
    let image = composed(session.project(), 0.1);
    let lit: Vec<(u32, u32)> =
        (0..720).flat_map(|y| (0..1280).map(move |x| (x, y))).filter(|&(x, y)| rgb(&image, x, y).iter().all(|c| *c > 200)).collect();
    assert!(!lit.is_empty(), "white letters");
    assert!(lit.iter().all(|&(x, y)| (64..640).contains(&x) && (480..720).contains(&y)), "all of them low and left");
}

#[test]
fn titles_are_redrawn_only_when_they_change() {
    let mut session = with_title(TitleStyle::Title, TitleChange::default());
    let clip = only_title(&session).id;
    let mut video = TimelineVideo::new(Arc::new(session.project().clone()));
    assert_eq!(video.seek(0.0, &|| false).unwrap().unwrap().decoded, 1);
    assert_eq!(video.seek(0.2, &|| false).unwrap().unwrap().decoded, 0, "kept");
    session.edit(&Edit::Place { clips: vec![clip], change: PlacementChange { x: Some(0.2), ..Default::default() }, reset: false, at: None }).unwrap();
    let mut video = TimelineVideo::reusing(Arc::new(session.project().clone()), Some(video), None);
    assert_eq!(video.seek(0.2, &|| false).unwrap().unwrap().decoded, 0, "moving it doesn't redraw it");
    session.edit(&Edit::SetTitle { clips: vec![clip], change: Box::new(TitleChange { text: Some("New".into()), ..Default::default() }) }).unwrap();
    let mut video = TimelineVideo::reusing(Arc::new(session.project().clone()), Some(video), None);
    assert_eq!(video.seek(0.2, &|| false).unwrap().unwrap().decoded, 1, "new words do");
}

#[test]
fn titles_are_exported_and_shown_to_agents() {
    // Alone and filling the frame, which is drawn like the rest all the same.
    let change = TitleChange { background: Some(Color::new(255, 255, 255, 255)), color: Some(Color::BLACK), ..Default::default() };
    let session = with_title(TitleStyle::Card, change);
    let project = Arc::new(session.project().clone());
    let out: PathBuf = std::env::temp_dir().join(format!("montague-titles-{}.mp4", std::process::id()));
    let done = export(project.clone(), &out, &Options::default(), &mut |_| true).unwrap();
    assert_eq!(done.frames, 12);
    let (mut media, _) = Media::open(&out).unwrap();
    let frame = media.next_frame().unwrap().expect("a frame").frame;
    let luma = |x: usize, y: usize| frame.data(0)[y * frame.stride(0) + x];
    assert!(luma(10, 10) > 225, "the white card reaches the corner: {}", luma(10, 10));
    let darkest = (400..680).flat_map(|y| (600..1300).map(move |x| (x, y))).map(|(x, y)| luma(x, y)).min().unwrap();
    assert!(darkest < 40, "black letters in the middle: {darkest}");
    let _ = std::fs::remove_file(&out);

    let pictures = stills::timeline_pictures(project, &[0.1]).unwrap();
    assert!(!stills::picture_jpegs(&pictures, 640).unwrap()[0].is_empty());
}

/// Writes each style as a PNG to look at, when `MONTAGUE_TITLES_OUT` names a
/// folder.
#[test]
#[ignore = "writes pictures to look at"]
fn pictures_of_every_style() {
    let Ok(dir) = std::env::var("MONTAGUE_TITLES_OUT") else { return };
    let plain = || Title { text: "Leaflogue 📚".into(), detail: "Notes from the books you read, all in one place".into(), ..Default::default() };
    let looks = [
        ("title", TitleStyle::Title, TitleChange { text: Some("Leaflogue 📚".into()), ..Default::default() }),
        ("card", TitleStyle::Card, TitleChange { text: Some("Leaflogue".into()), detail: Some(plain().detail), ..Default::default() }),
        ("lower", TitleStyle::LowerThird, TitleChange { text: Some("Kavan Thakkar".into()), detail: Some("Maker of Leaflogue".into()), ..Default::default() }),
        ("caption", TitleStyle::Caption, TitleChange { text: Some("Every book keeps the quotes you saved, and the threads between them".into()), ..Default::default() }),
        (
            "outline",
            TitleStyle::Title,
            TitleChange {
                text: Some("Outlined મોન્ટેગ".into()),
                italic: Some(true),
                color: Some(Color::new(255, 60, 60, 255)),
                outline: Some(Color::WHITE),
                outline_width: Some(0.06),
                shadow: Some(1.0),
                ..Default::default()
            },
        ),
    ];
    for (name, style, change) in looks {
        let mut session = with_title(style, change);
        let clip = only_title(&session).id;
        if name == "outline" {
            session.edit(&Edit::Place { clips: vec![clip], change: PlacementChange { rotation: Some(-8.0), scale: Some(1.4), ..Default::default() }, reset: false, at: None }).unwrap();
        }
        let mut image = composed(session.project(), 0.1);
        // Grey rather than black, to see shadows and backgrounds.
        if style != TitleStyle::Card {
            let shown = TimelineVideo::new(Arc::new(session.project().clone())).seek(0.1, &|| false).unwrap().unwrap();
            let grey = VideoFrame { planes: VideoFrame::black(16.0 / 9.0).planes.map(|mut p| { p.data.fill(130); p }), ..VideoFrame::black(16.0 / 9.0) };
            let mut layers = shown.picture.layers.clone();
            layers.insert(0, montague_lib::preview::Layer { frame: Arc::new(grey), placement: Default::default(), own_size: None, look: Default::default(), effect: Default::default(), edge: None });
            image = Compositor::new(FRAME.0, FRAME.1).unwrap().draw(Arc::new(montague_lib::preview::Picture { layers, aspect: 16.0 / 9.0 })).unwrap();
        }
        let mut ppm = format!("P6 {} {} 255\n", image.width, image.height).into_bytes();
        ppm.extend(image.data.as_chunks::<4>().0.iter().flat_map(|p| [p[2], p[1], p[0]]));
        std::fs::write(PathBuf::from(&dir).join(format!("{name}.ppm")), ppm).unwrap();
    }
}
