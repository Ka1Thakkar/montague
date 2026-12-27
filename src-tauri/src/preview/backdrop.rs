//! The blurred, darkened copy of a picture that fills what the picture itself
//! leaves of the frame. It is made small, as nothing sharp is left in it, and
//! enlarged when it is drawn.

use super::{Plane, VideoFrame};

/// Its longer side, pixels.
const SIDE: usize = 160;
/// How far each of the passes that blur it reaches, pixels. Three of them
/// come close to a Gaussian.
const REACH: usize = 5;
const PASSES: usize = 3;
/// How bright it is, so the picture stands out from it.
const BRIGHT: f32 = 0.6;
/// The most samples read across, and down, for a pixel of it.
const SAMPLES: usize = 4;

/// The middle of `frame` that fills a frame of shape `aspect` (width over
/// height), blurred.
pub fn of(frame: &VideoFrame, aspect: f64) -> VideoFrame {
    let side = |part: f64| ((SIDE as f64 * part).round() as usize).max(2);
    let (width, height) = if aspect >= 1.0 { (SIDE, side(1.0 / aspect)) } else { (side(aspect), SIDE) };
    // How much of the picture is used, across and down.
    let own = if frame.display_aspect > 0.0 { frame.display_aspect } else { aspect };
    let (across, down) = ((aspect / own).min(1.0), (own / aspect).min(1.0));
    let black = if frame.full_range { 0.0 } else { 16.0 };
    let plane = |i: usize| {
        let mut values = shrink(&frame.planes[i], (across, down), (width, height));
        for _ in 0..PASSES {
            values = smooth(&smooth(&values, width), height);
        }
        // Towards black: no light, and no colour.
        let none = if i == 0 { black } else { 128.0 };
        let data = values.iter().map(|v| (none + (v - none) * BRIGHT).round().clamp(0.0, 255.0) as u8).collect();
        Plane { data, stride: width as u32, width: width as u32, height: height as u32 }
    };
    VideoFrame { planes: std::array::from_fn(plane), pts: frame.pts, display_aspect: aspect, matrix: frame.matrix, full_range: frame.full_range, alpha: None }
}

/// The middle `part` of `plane`, across and down, at another size.
fn shrink(plane: &Plane, part: (f64, f64), (width, height): (usize, usize)) -> Vec<f32> {
    // Where in the plane the samples for each pixel are.
    let places = |size: u32, part: f64, count: usize| -> Vec<usize> {
        let size = f64::from(size);
        let (from, step) = (size * (1.0 - part) / 2.0, size * part / (count * SAMPLES) as f64);
        (0..count * SAMPLES).map(|i| ((from + (i as f64 + 0.5) * step) as usize).min(size as usize - 1)).collect()
    };
    let (xs, ys) = (places(plane.width, part.0, width), places(plane.height, part.1, height));
    let mut out = Vec::with_capacity(width * height);
    for rows in ys.chunks(SAMPLES) {
        for columns in xs.chunks(SAMPLES) {
            let sum: u32 = rows.iter().flat_map(|y| columns.iter().map(move |x| u32::from(plane.data[y * plane.stride as usize + x]))).sum();
            out.push(sum as f32 / (SAMPLES * SAMPLES) as f32);
        }
    }
    out
}

/// Averages each value with those near it in its row, and turns the result on
/// its side, so doing it twice does both ways.
fn smooth(values: &[f32], width: usize) -> Vec<f32> {
    let height = values.len() / width;
    let mut out = vec![0.0; values.len()];
    for (y, row) in values.chunks(width).enumerate() {
        // Past its ends, a row goes on as it ends.
        let at = |x: isize| row[x.clamp(0, width as isize - 1) as usize];
        let reach = REACH as isize;
        let mut sum: f32 = (-reach..=reach).map(at).sum();
        for x in 0..width {
            out[x * height + y] = sum / (2 * REACH + 1) as f32;
            sum += at(x as isize + reach + 1) - at(x as isize - reach);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bright on the left half and dark on the right, in a grey picture.
    fn halves(width: u32, height: u32) -> VideoFrame {
        let luma = (0..width * height).map(|i| if i % width < width / 2 { 216 } else { 16 }).collect();
        let grey = || Plane { data: vec![128; (width / 2 * height / 2) as usize], stride: width / 2, width: width / 2, height: height / 2 };
        VideoFrame { planes: [Plane { data: luma, stride: width, width, height }, grey(), grey()], pts: 0.0, display_aspect: f64::from(width) / f64::from(height), matrix: 0, full_range: false, alpha: None }
    }

    #[test]
    fn it_has_the_frames_shape_and_is_darker_and_soft() {
        let made = of(&halves(320, 180), 9.0 / 16.0);
        let y = &made.planes[0];
        assert_eq!((y.width, y.height), (90, 160));
        let row = &y.data[80 * 90..81 * 90];
        // 16 + 200 × 0.6, and black.
        assert_eq!((row[0], row[89]), (136, 16));
        assert!(row.windows(2).all(|w| w[0] >= w[1] && w[0] - w[1] < 15), "no edge is left: {row:?}");
        assert!(made.planes[1].data.iter().all(|v| *v == 128), "still grey");
        assert!((made.display_aspect - 9.0 / 16.0).abs() < 1e-9);
    }

    #[test]
    fn a_tall_picture_fills_a_wide_frame_too() {
        let made = of(&halves(90, 160), 16.0 / 9.0);
        assert_eq!((made.planes[0].width, made.planes[0].height), (160, 90));
        assert_eq!((made.planes[0].data[0], made.planes[0].data[159]), (136, 16));
    }
}
