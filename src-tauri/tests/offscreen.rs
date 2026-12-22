//! Headless tests of the offscreen renderer, which is how the Linux preview
//! draws: YUV in, letterboxed BGRA out, read back from the GPU. They need a
//! GPU adapter; a software one such as Mesa's lavapipe will do.

use std::sync::{Arc, Mutex};

use montague_lib::preview::renderer::{Compositor, Image, Output, Renderer, View};
use montague_lib::preview::lut::Cube;
use montague_lib::preview::{Effect, Layer, Look, Picture, Plane, VideoFrame};
use montague_lib::project::{Color, Crop, Grade, Lut, Placement};

/// A 64×36 limited-range BT.709 frame: the left half is pure red and the
/// right half white.
fn red_and_white() -> VideoFrame {
    let (w, h) = (64u32, 36u32);
    let luma = (0..h).flat_map(|_| (0..w).map(move |x| if x < w / 2 { 63 } else { 235 })).collect();
    let chroma = |red: u8| (0..h / 2).flat_map(move |_| (0..w / 2).map(move |x| if x < w / 4 { red } else { 128 })).collect();
    VideoFrame {
        planes: [
            Plane { data: luma, stride: w, width: w, height: h },
            Plane { data: chroma(102), stride: w / 2, width: w / 2, height: h / 2 },
            Plane { data: chroma(240), stride: w / 2, width: w / 2, height: h / 2 },
        ],
        pts: 0.0,
        display_aspect: w as f64 / h as f64,
        matrix: 0,
        full_range: false,
        alpha: None,
    }
}

/// Draws `frame` offscreen at `width`×`height` and returns the picture.
fn draw(frame: Option<VideoFrame>, width: u32, height: u32) -> Image {
    draw_view(frame, width, height, View::default())
}

fn draw_view(frame: Option<VideoFrame>, width: u32, height: u32, view: View) -> Image {
    let drawn = Arc::new(Mutex::new(None));
    let sink = {
        let drawn = drawn.clone();
        Box::new(move |image| *drawn.lock().unwrap() = Some(image))
    };
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let mut renderer = Renderer::new(instance, Output::Offscreen(sink)).expect("a GPU adapter, or a software one");
    renderer.resize(width, height);
    renderer.set_view(view);
    if let Some(frame) = frame {
        let layers = vec![Layer { frame: Arc::new(frame), placement: Placement::default(), own_size: None, look: Default::default(), effect: Default::default() }];
        renderer.show(Arc::new(Picture { layers, aspect: 16.0 / 9.0 })).unwrap();
    }
    assert!(renderer.draw(), "the draw handed nothing over");
    drawn.lock().unwrap().take().expect("a picture")
}

/// The pixel at (x, y) as (red, green, blue).
fn rgb(image: &Image, x: u32, y: u32) -> (u8, u8, u8) {
    let i = ((y * image.width + x) * 4) as usize;
    let [b, g, r, a] = image.data[i..i + 4] else { unreachable!() };
    assert_eq!(a, 255, "pictures are opaque");
    (r, g, b)
}

fn near(got: (u8, u8, u8), want: (u8, u8, u8), what: &str) {
    let close = |a: u8, b: u8| a.abs_diff(b) <= 6;
    assert!(close(got.0, want.0) && close(got.1, want.1) && close(got.2, want.2), "{what}: got {got:?}, want {want:?}");
}

#[test]
fn draws_the_frame_in_bgra_at_the_size_asked() {
    let image = draw(Some(red_and_white()), 128, 72);
    assert_eq!((image.width, image.height), (128, 72));
    assert_eq!(image.data.len(), 128 * 72 * 4, "rows are packed, with no GPU row padding");
    near(rgb(&image, 16, 36), (255, 0, 0), "the left half");
    near(rgb(&image, 112, 36), (255, 255, 255), "the right half");
    near(rgb(&image, 127, 71), (255, 255, 255), "the last pixel");
}

#[test]
fn letterboxes_a_frame_into_a_wider_picture() {
    // 16:9 in 250×72: the frame is 128 wide, centred, with black either side.
    let image = draw(Some(red_and_white()), 250, 72);
    near(rgb(&image, 30, 36), (0, 0, 0), "the left bar");
    near(rgb(&image, 70, 36), (255, 0, 0), "the frame's left half");
    near(rgb(&image, 180, 36), (255, 255, 255), "the frame's right half");
    near(rgb(&image, 220, 36), (0, 0, 0), "the right bar");
}

#[test]
fn draws_black_before_any_frame() {
    let image = draw(None, 300, 2);
    near(rgb(&image, 0, 0), (0, 0, 0), "the first pixel");
    near(rgb(&image, 299, 1), (0, 0, 0), "the last pixel");
}

#[test]
fn zooms_and_moves_the_picture() {
    // Twice the size, moved a quarter right and down: the picture's centre,
    // where red meets white, is at (96, 54), and its top left is off screen.
    let image = draw_view(Some(red_and_white()), 128, 72, View { zoom: 2.0, x: 0.25, y: 0.25 });
    near(rgb(&image, 90, 36), (255, 0, 0), "left of the picture's centre");
    near(rgb(&image, 102, 36), (255, 255, 255), "right of it");
    // Half the size, moved up a quarter: black below.
    let image = draw_view(Some(red_and_white()), 128, 72, View { zoom: 0.5, x: 0.0, y: -0.25 });
    near(rgb(&image, 40, 2), (255, 0, 0), "at the top");
    near(rgb(&image, 40, 40), (0, 0, 0), "below the picture");
}

/// A `w`×`h` frame of one colour, white or black.
fn flat(w: u32, h: u32, luma: u8) -> VideoFrame {
    let plane = |value: u8, w: u32, h: u32| Plane { data: vec![value; (w * h) as usize], stride: w, width: w, height: h };
    VideoFrame {
        planes: [plane(luma, w, h), plane(128, w / 2, h / 2), plane(128, w / 2, h / 2)],
        display_aspect: f64::from(w) / f64::from(h),
        ..red_and_white()
    }
}

/// Draws layers, bottom to top, in a 16:9 frame 160 wide.
fn compose(layers: Vec<(VideoFrame, Placement)>) -> Image {
    let layers = layers.into_iter().map(|(frame, placement)| Layer { frame: Arc::new(frame), placement, own_size: None, look: Default::default(), effect: Default::default() }).collect();
    let mut compositor = Compositor::new(160, 90).expect("a GPU adapter, or a software one");
    compositor.draw(Arc::new(Picture { layers, aspect: 16.0 / 9.0 })).unwrap()
}

const WHITE: (u8, u8, u8) = (255, 255, 255);
const BLACK: (u8, u8, u8) = (0, 0, 0);
const RED: (u8, u8, u8) = (255, 0, 0);

#[test]
fn layers_are_placed_sized_and_blended() {
    // A quarter-size picture in the lower right corner over red and white.
    let corner = Placement { x: 0.25, y: 0.25, scale: 0.5, ..Default::default() };
    let image = compose(vec![(red_and_white(), Placement::default()), (flat(64, 36, 16), corner)]);
    near(rgb(&image, 120, 67), BLACK, "the middle of the small picture");
    near(rgb(&image, 81, 46), BLACK, "its top left");
    near(rgb(&image, 158, 88), BLACK, "its bottom right");
    near(rgb(&image, 120, 43), WHITE, "above it");
    near(rgb(&image, 70, 67), RED, "left of it");

    let half = Placement { opacity: 0.5, ..Default::default() };
    let image = compose(vec![(red_and_white(), Placement::default()), (flat(64, 36, 16), half)]);
    near(rgb(&image, 40, 45), (128, 0, 0), "half see-through over red");
    near(rgb(&image, 120, 45), (128, 128, 128), "and over white");
}

#[test]
fn a_picture_of_another_shape_is_fitted_and_shows_what_is_below() {
    // Square in 16:9: 90 wide in the middle.
    let image = compose(vec![(red_and_white(), Placement::default()), (flat(64, 64, 16), Placement::default())]);
    near(rgb(&image, 30, 45), RED, "left of the square");
    near(rgb(&image, 40, 45), BLACK, "in the square");
    near(rgb(&image, 128, 45), WHITE, "right of it");
}

#[test]
fn pictures_turn_clockwise_without_changing_shape() {
    // Half size is 80x45; a quarter turn makes it 45x80, red side up.
    let turned = Placement { scale: 0.5, rotation: 90.0, ..Default::default() };
    let image = compose(vec![(red_and_white(), turned)]);
    near(rgb(&image, 80, 15), RED, "the left side is on top");
    near(rgb(&image, 80, 75), WHITE, "the right side is below");
    near(rgb(&image, 60, 15), RED, "as wide as it was high");
    near(rgb(&image, 54, 45), BLACK, "and no wider");
    near(rgb(&image, 80, 2), BLACK, "nor higher than it was wide");
}

#[test]
fn a_crop_leaves_the_rest_where_it_was() {
    let crop = Crop { left: 0.25, top: 0.5, ..Default::default() };
    let image = compose(vec![(red_and_white(), Placement { crop, ..Default::default() })]);
    near(rgb(&image, 36, 70), BLACK, "left of the crop");
    near(rgb(&image, 60, 40), BLACK, "above it");
    near(rgb(&image, 60, 70), RED, "what is left of the red half");
    near(rgb(&image, 120, 70), WHITE, "the white half");
}

#[test]
fn see_through_parts_show_what_is_below() {
    // White, solid on its left half only.
    let alpha = Plane { data: (0..36).flat_map(|_| (0..64).map(|x| if x < 32 { 255 } else { 0 })).collect(), stride: 64, width: 64, height: 36 };
    let logo = VideoFrame { alpha: Some(alpha), ..flat(64, 36, 235) };
    let image = compose(vec![(flat(64, 36, 16), Placement::default()), (logo, Placement::default())]);
    near(rgb(&image, 40, 45), WHITE, "the solid half");
    near(rgb(&image, 120, 45), BLACK, "the see-through half");
}

#[test]
fn pictures_are_cut_off_at_the_frame() {
    // A 16:9 frame in a square target has bars above and below; a picture
    // bigger than the frame doesn't spill into them.
    let layers = vec![Layer { frame: Arc::new(flat(64, 36, 235)), placement: Placement { scale: 3.0, ..Default::default() }, own_size: None, look: Default::default(), effect: Default::default() }];
    let mut compositor = Compositor::new(160, 160).unwrap();
    let image = compositor.draw(Arc::new(Picture { layers, aspect: 16.0 / 9.0 })).unwrap();
    near(rgb(&image, 80, 80), WHITE, "in the frame");
    near(rgb(&image, 80, 30), BLACK, "above it");
    near(rgb(&image, 80, 130), BLACK, "below it");
}

#[test]
fn a_picture_drawn_very_small_is_averaged() {
    // One-pixel black and white columns, 16 times too fine to draw: grey,
    // rather than whichever columns the samples land on.
    let (w, h) = (640u32, 360u32);
    let luma = (0..h).flat_map(|_| (0..w).map(|x| if x % 8 < 4 { 16 } else { 235 })).collect();
    let fine = VideoFrame { planes: { let [_, u, v] = flat(w, h, 16).planes; [Plane { data: luma, stride: w, width: w, height: h }, u, v] }, ..flat(w, h, 16) };
    let image = compose(vec![(fine, Placement { scale: 0.5, ..Default::default() })]);
    let (r, _, _) = rgb(&image, 80, 45);
    assert!((100..156).contains(&r), "grey, not {r}");
}

#[test]
fn a_frame_a_hair_off_its_target_has_no_dark_edges() {
    // An odd-sized project drawn at the even size nearest it.
    let layers = vec![Layer { frame: Arc::new(flat(64, 36, 235)), placement: Placement::default(), own_size: None, look: Default::default(), effect: Default::default() }];
    let mut compositor = Compositor::new(160, 90).unwrap();
    let image = compositor.draw(Arc::new(Picture { layers, aspect: 161.0 / 90.9 })).unwrap();
    for (x, y) in [(0, 45), (159, 45), (80, 0), (80, 89)] {
        near(rgb(&image, x, y), WHITE, "an edge");
    }
}

/// A flat frame of `luma`, drawn with `grade`, and `lut` when it has one.
fn graded(compositor: &mut Compositor, luma: u8, grade: Grade, lut: Option<&str>) -> (u8, u8, u8) {
    let lut = lut.map(|text| Arc::new(Cube::parse(text.as_bytes()).unwrap()));
    let look = Look { grade, lut };
    let layers = vec![Layer { frame: Arc::new(flat(64, 36, luma)), placement: Placement::default(), own_size: None, look, effect: Effect::default() }];
    let image = compositor.draw(Arc::new(Picture { layers, aspect: 16.0 / 9.0 })).unwrap();
    rgb(&image, 80, 45)
}

#[test]
fn colours_change_as_asked() {
    // 126 is the middle grey, (128, 128, 128).
    let mut compositor = Compositor::new(160, 90).unwrap();
    let mut grey = |g: Grade| graded(&mut compositor, 126, g, None);
    near(grey(Grade::default()), (128, 128, 128), "as shot");
    // A stop more light is 2^(1/2.4) = 1.335 times the number for it.
    near(grey(Grade { exposure: 1.0, ..Default::default() }), (171, 171, 171), "a stop up");
    near(grey(Grade { exposure: -1.0, ..Default::default() }), (96, 96, 96), "a stop down");
    // Contrast turns about the middle; from a darker grey, it is darker.
    near(grey(Grade { contrast: 1.0, ..Default::default() }), (128, 128, 128), "the middle stays");
    // Warm is more red than blue, and about as bright.
    let (r, g, b) = grey(Grade { temperature: 1.0, ..Default::default() });
    assert!(r > 140 && b < 110 && (120..=135).contains(&g), "{r} {g} {b}");
    let (r, g, b) = grey(Grade { tint: 1.0, ..Default::default() });
    assert!(g < r && g < b && r == b, "{r} {g} {b}");
    near(graded(&mut compositor, 71, Grade { contrast: 1.0, ..Default::default() }, None), BLACK, "a quarter goes to black");
    // Each end by itself, and never past the next brightness.
    let mut greys = |g: Grade| -> Vec<u8> { (16..=235).step_by(3).map(|y| graded(&mut compositor, y, g.clone(), None).1).collect() };
    let up = greys(Grade { shadows: 1.0, ..Default::default() });
    let down = greys(Grade { shadows: -1.0, ..Default::default() });
    assert!(up.is_sorted() && down.is_sorted(), "{up:?} {down:?}");
    assert!(up[16] > down[16] + 40, "{} {}", up[16], down[16]);
    assert!(up.last() == down.last(), "white stays");
    let both = greys(Grade { shadows: 1.0, highlights: -1.0, ..Default::default() });
    assert!(both.is_sorted(), "{both:?}");
}

/// Turns every colour into its opposite.
const NEGATIVE: &str = "LUT_3D_SIZE 2\n1 1 1\n0 1 1\n1 0 1\n0 0 1\n1 1 0\n0 1 0\n1 0 0\n0 0 0\n";

#[test]
fn a_lut_turns_colours_into_others() {
    let mut compositor = Compositor::new(160, 90).unwrap();
    let with = |amount: f64| Grade { lut: Some(Lut { path: "Negative.cube".into(), amount }), ..Default::default() };
    near(graded(&mut compositor, 235, with(1.0), Some(NEGATIVE)), BLACK, "white is black");
    near(graded(&mut compositor, 71, with(1.0), Some(NEGATIVE)), (191, 191, 191), "between its places");
    near(graded(&mut compositor, 235, with(0.5), Some(NEGATIVE)), (128, 128, 128), "half of it");
    near(graded(&mut compositor, 235, with(1.0), None), WHITE, "one that couldn't be read");
    // It comes before the rest: black, then a stop up is black still.
    near(graded(&mut compositor, 235, Grade { exposure: 1.0, ..with(1.0) }, Some(NEGATIVE)), BLACK, "before the exposure");
    // Of red, only the red goes, so the axes are the right way round.
    let lut = Arc::new(Cube::parse(NEGATIVE.as_bytes()).unwrap());
    let look = Look { grade: with(1.0), lut: Some(lut) };
    let layer = Layer { frame: Arc::new(red_and_white()), placement: Placement::default(), own_size: None, look, effect: Effect { tint: None, window: None } };
    let mut draw = |layer: Layer| compositor.draw(Arc::new(Picture { layers: vec![layer], aspect: 16.0 / 9.0 })).unwrap();
    near(rgb(&draw(layer.clone()), 30, 45), (0, 255, 255), "red");
    // A fade to a colour is to that colour, whatever the LUT makes of it.
    let red = Color { r: 255, g: 0, b: 0, a: 255 };
    near(rgb(&draw(Layer { effect: Effect { tint: Some((red, 1.0)), window: None }, ..layer }), 130, 45), RED, "faded to red");
}

/// Writes a still with each change of colour to look at, when
/// `MONTAGUE_COLOUR_IN` names a still and `MONTAGUE_COLOUR_OUT` a folder.
#[test]
#[ignore = "writes pictures to look at"]
fn pictures_of_every_colour() {
    let (Ok(still), Ok(dir)) = (std::env::var("MONTAGUE_COLOUR_IN"), std::env::var("MONTAGUE_COLOUR_OUT")) else { return };
    let frame = Arc::new(montague_lib::preview::decode::still(std::path::Path::new(&still)).unwrap());
    let mut compositor = Compositor::new(480, 270).unwrap();
    let g = Grade::default;
    let grades = [
        ("as-shot", g()),
        ("exposure+1", Grade { exposure: 1.0, ..g() }),
        ("exposure-1", Grade { exposure: -1.0, ..g() }),
        ("contrast+50", Grade { contrast: 0.5, ..g() }),
        ("contrast-50", Grade { contrast: -0.5, ..g() }),
        ("highlights-100", Grade { highlights: -1.0, ..g() }),
        ("highlights+100", Grade { highlights: 1.0, ..g() }),
        ("shadows+100", Grade { shadows: 1.0, ..g() }),
        ("shadows-100", Grade { shadows: -1.0, ..g() }),
        ("warmth+50", Grade { temperature: 0.5, ..g() }),
        ("warmth-50", Grade { temperature: -0.5, ..g() }),
        ("tint+50", Grade { tint: 0.5, ..g() }),
        ("tint-50", Grade { tint: -0.5, ..g() }),
        ("saturation+50", Grade { saturation: 0.5, ..g() }),
        ("saturation-100", Grade { saturation: -1.0, ..g() }),
    ];
    for (i, (name, grade)) in grades.into_iter().enumerate() {
        let layer = Layer { frame: frame.clone(), placement: Placement::default(), own_size: None, look: Look { grade, lut: None }, effect: Effect::default() };
        let image = compositor.draw(Arc::new(Picture { layers: vec![layer], aspect: 16.0 / 9.0 })).unwrap();
        let mut ppm = format!("P6 {} {} 255\n", image.width, image.height).into_bytes();
        ppm.extend(image.data.as_chunks::<4>().0.iter().flat_map(|p| [p[2], p[1], p[0]]));
        std::fs::write(std::path::Path::new(&dir).join(format!("{i:02}-{name}.ppm")), ppm).unwrap();
    }
}
