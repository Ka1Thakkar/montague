//! The blend of two colours a picture can be set on. It is made small and
//! enlarged when it is drawn.

use super::VideoFrame;
use super::titles::to_frame;
use crate::project::Color;

/// Its sides, pixels.
const SIDE: u32 = 64;

/// From one colour at the top left to another at the bottom right.
pub fn blend(from: Color, to: Color) -> VideoFrame {
    let pixels = (0..SIDE * SIDE).flat_map(|i| {
        let part = f64::from(i % SIDE + i / SIDE) / f64::from(2 * (SIDE - 1));
        let mix = |a: u8, b: u8| (f64::from(a) + (f64::from(b) - f64::from(a)) * part).round() as u8;
        [mix(from.r, to.r), mix(from.g, to.g), mix(from.b, to.b), 255]
    });
    to_frame(&pixels.collect::<Vec<_>>(), SIDE, SIDE, from, false, 1.0)
}
