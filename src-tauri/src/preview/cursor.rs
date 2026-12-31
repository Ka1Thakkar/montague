//! Pictures of the pointer, and of the ring where it clicks, drawn over a
//! recording of the screen. They are Montague's own, so they are sharp at any
//! size.

use std::f64::consts::PI;
use std::sync::Arc;

use vello_cpu::kurbo::{Affine, BezPath, Cap, Circle, Join, Point, Rect, RoundedRect, Shape as _, Stroke, Vec2};
use vello_cpu::{Pixmap, RenderContext, Resources};

use super::VideoFrame;
use super::titles::{paint, to_frame};
use crate::project::Color;
use crate::screen::pointer::Shape;

const BLACK: Color = Color::new(0x11, 0x11, 0x11, 255);
const WHITE: Color = Color::new(255, 255, 255, 255);
const SHADE: Color = Color::new(0, 0, 0, 0x0b);

/// How wide the light edge of a dark shape is, points.
const RIM: f64 = 1.2;
/// Room around a shape for its rim and shadow, points.
const MARGIN: f64 = 4.0;
/// From one density they are drawn at to the next.
const STEP: f64 = 1.25;
/// Pixels for a point, at most.
const DENSEST: f64 = 32.0;
/// Pictures kept.
const MOST_KEPT: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum What {
    Pointer(Shape),
    Ring(Color),
}

/// A picture, and how it is laid out, in points of the screen.
#[derive(Clone)]
pub struct Art {
    pub frame: Arc<VideoFrame>,
    pub size: (f64, f64),
    /// The place in it that points.
    pub hot: (f64, f64),
}

/// The radius of a ring's picture, points.
pub const RING: f64 = 16.0;

/// Those drawn so far.
#[derive(Default)]
pub struct Arts(Vec<(What, i32, Art)>);

impl Arts {
    /// `what`, sharp at `density` pixels for a point.
    pub fn get(&mut self, what: What, density: f64) -> Art {
        // Never fewer pixels than it is shown at, nor many more.
        let step = (density.clamp(1.0, DENSEST).ln() / STEP.ln()).ceil() as i32;
        if let Some((.., art)) = self.0.iter().find(|(w, s, _)| (*w, *s) == (what, step)) {
            return art.clone();
        }
        if self.0.len() >= MOST_KEPT {
            self.0.remove(0);
        }
        let art = draw(what, STEP.powi(step));
        self.0.push((what, step, art.clone()));
        art
    }
}

/// The part of the screen a shape takes, with the place that points at zero.
fn bounds(what: What) -> Rect {
    match what {
        What::Ring(_) => Rect::new(-RING, -RING, RING, RING),
        What::Pointer(shape) => match shape {
            Shape::Arrow | Shape::Hidden => Rect::new(0.0, 0.0, 11.6, 18.4),
            Shape::Text => Rect::new(-3.5, -9.0, 3.5, 9.0),
            Shape::Hand => Rect::new(-6.5, -1.5, 9.5, 17.0),
            Shape::Grab => Rect::new(-8.0, -7.0, 8.0, 8.0),
            Shape::Cross => Rect::new(-8.0, -8.0, 8.0, 8.0),
            Shape::Across => Rect::new(-10.0, -5.0, 10.0, 5.0),
            Shape::Down => Rect::new(-5.0, -10.0, 5.0, 10.0),
        },
    }
}

fn draw(what: What, density: f64) -> Art {
    let mut room = bounds(what);
    if matches!(what, What::Pointer(_)) {
        room = room.inflate(MARGIN, MARGIN);
    }
    let (width, height) = ((room.width() * density).ceil() as u16, (room.height() * density).ceil() as u16);
    let mut ctx = RenderContext::new(width, height);
    ctx.set_transform(Affine::scale(density) * Affine::translate(-room.origin().to_vec2()));
    match what {
        What::Ring(color) => ring(&mut ctx, color),
        What::Pointer(shape) => pointer(&mut ctx, shape),
    }
    ctx.flush();
    let mut pixmap = Pixmap::new(width, height);
    ctx.render(&mut pixmap, &mut Resources::new());
    let (w, h) = (f64::from(width) / density, f64::from(height) / density);
    let edge = match what {
        What::Ring(color) => color,
        What::Pointer(_) => BLACK,
    };
    let frame = to_frame(pixmap.data_as_u8_slice(), width.into(), height.into(), edge, true, w / h);
    Art { frame: Arc::new(frame), size: (w, h), hot: (-room.x0, -room.y0) }
}

fn ring(ctx: &mut RenderContext, color: Color) {
    let line = 1.6;
    let circle = |r: f64| Circle::new(Point::ZERO, r).to_path(0.01);
    ctx.set_paint(paint(Color { a: 0x60, ..color }));
    ctx.fill_path(&circle(RING - line));
    ctx.set_paint(paint(color));
    ctx.set_stroke(Stroke::new(line));
    ctx.stroke_path(&circle(RING - line));
}

fn pointer(ctx: &mut RenderContext, shape: Shape) {
    match shape {
        Shape::Arrow => filled(ctx, &closed(&[(0.0, 0.0), (0.0, 16.0), (3.7, 12.7), (6.1, 18.2), (8.6, 17.1), (6.2, 11.7), (11.3, 11.4)])),
        Shape::Text => {
            let mut p = BezPath::new();
            p.move_to((-3.0, -8.5));
            p.quad_to((0.0, -8.5), (0.0, -6.5));
            p.line_to((0.0, 6.5));
            p.quad_to((0.0, 8.5), (-3.0, 8.5));
            p.move_to((3.0, -8.5));
            p.quad_to((0.0, -8.5), (0.0, -6.5));
            p.move_to((0.0, 6.5));
            p.quad_to((0.0, 8.5), (3.0, 8.5));
            lined(ctx, &p, 1.3);
        }
        Shape::Cross => {
            let mut p = BezPath::new();
            for (x, y) in [(8.0, 0.0), (0.0, 8.0)] {
                p.move_to((-x, -y));
                p.line_to((x, y));
            }
            lined(ctx, &p, 1.3);
        }
        Shape::Across => filled(ctx, &both_ways()),
        Shape::Down => filled(ctx, &(Affine::rotate(PI / 2.0) * both_ways())),
        Shape::Hand => {
            let finger = |x: f64, top: f64, bottom: f64| RoundedRect::new(x, top, x + 3.2, bottom, 1.6);
            let thumb = Affine::translate((-3.6, 9.6)) * Affine::rotate(-0.7) * RoundedRect::new(-1.6, -3.4, 1.6, 4.0, 1.6).to_path(0.01);
            hand(ctx, &[finger(-1.6, -1.2, 11.0), finger(1.6, 4.6, 11.0), finger(4.4, 5.3, 11.0), finger(6.1, 6.2, 12.0)], &thumb, RoundedRect::new(-2.8, 8.2, 9.3, 16.4, 3.4));
        }
        Shape::Grab => {
            let finger = |x: f64, top: f64| RoundedRect::new(x, top, x + 3.4, 2.0, 1.7);
            let thumb = Affine::translate((-5.4, 1.2)) * Affine::rotate(-0.6) * RoundedRect::new(-1.6, -2.4, 1.6, 3.4, 1.6).to_path(0.01);
            hand(ctx, &[finger(-5.4, -5.2), finger(-2.4, -6.2), finger(0.8, -5.9), finger(3.8, -4.6)], &thumb, RoundedRect::new(-5.0, -2.4, 7.2, 7.4, 3.6));
        }
        Shape::Hidden => {}
    }
}

fn closed(points: &[(f64, f64)]) -> BezPath {
    let mut p = BezPath::new();
    p.move_to(points[0]);
    for &to in &points[1..] {
        p.line_to(to);
    }
    p.close_path();
    p
}

/// An arrow to the left and to the right.
fn both_ways() -> BezPath {
    closed(&[(-9.5, 0.0), (-5.0, -4.5), (-5.0, -1.1), (5.0, -1.1), (5.0, -4.5), (9.5, 0.0), (5.0, 4.5), (5.0, 1.1), (-5.0, 1.1), (-5.0, 4.5)])
}

fn round(width: f64) -> Stroke {
    Stroke::new(width).with_join(Join::Round).with_caps(Cap::Round)
}

/// A soft shadow a little below `path`, which is drawn this much wider.
fn shadow(ctx: &mut RenderContext, path: &BezPath, width: f64) {
    let below = Affine::translate(Vec2::new(0.0, 0.9)) * path;
    ctx.set_paint(paint(SHADE));
    for i in 0..9 {
        ctx.set_stroke(round(width + 0.45 * f64::from(i)));
        ctx.stroke_path(&below);
    }
}

/// Dark, with a light edge.
fn filled(ctx: &mut RenderContext, path: &BezPath) {
    shadow(ctx, path, 2.0 * RIM);
    ctx.set_paint(paint(WHITE));
    ctx.set_stroke(round(2.0 * RIM));
    ctx.stroke_path(path);
    ctx.set_paint(paint(BLACK));
    ctx.fill_path(path);
}

fn lined(ctx: &mut RenderContext, path: &BezPath, width: f64) {
    shadow(ctx, path, width + 2.0);
    for (color, width) in [(WHITE, width + 2.0), (BLACK, width)] {
        ctx.set_paint(paint(color));
        ctx.set_stroke(round(width));
        ctx.stroke_path(path);
    }
}

/// Light, with a dark edge all round and between its fingers.
fn hand(ctx: &mut RenderContext, fingers: &[RoundedRect], thumb: &BezPath, palm: RoundedRect) {
    let fingers: Vec<BezPath> = fingers.iter().map(|f| f.to_path(0.01)).collect();
    let palm = palm.to_path(0.01);
    let mut all = BezPath::new();
    for part in fingers.iter().chain([thumb, &palm]) {
        all.extend(part.iter());
    }
    shadow(ctx, &all, 1.8);
    ctx.set_paint(paint(BLACK));
    ctx.set_stroke(round(1.8));
    ctx.stroke_path(&all);
    for part in &fingers {
        ctx.set_paint(paint(BLACK));
        ctx.set_stroke(round(0.9));
        ctx.stroke_path(part);
        ctx.set_paint(paint(WHITE));
        ctx.fill_path(part);
    }
    ctx.set_paint(paint(WHITE));
    ctx.fill_path(thumb);
    ctx.fill_path(&palm);
}
