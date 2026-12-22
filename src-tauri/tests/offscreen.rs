//! Headless tests of the offscreen renderer, which is how the Linux preview
//! draws: YUV in, letterboxed BGRA out, read back from the GPU. They need a
//! GPU adapter; a software one such as Mesa's lavapipe will do.

use std::sync::{Arc, Mutex};

use montague_lib::preview::renderer::{Image, Output, Renderer, View};
use montague_lib::preview::{Plane, VideoFrame};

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
        renderer.show(Arc::new(frame)).unwrap();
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
