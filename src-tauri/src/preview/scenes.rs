//! Draws scenes: each layer where its values have it at one moment. As with
//! cards, everything in a picture follows from the scene and that moment, so
//! the preview and an export draw the same.

use std::collections::HashMap;
use std::sync::Arc;

use parley::{Alignment, Layout, PositionedLayoutItem};
use vello_cpu::kurbo::{Affine, BezPath, Cap, Ellipse, Join, ParamCurve, ParamCurveArclen, ParamCurveDeriv, PathEl, PathSeg, Point, Rect, RoundedRect, Shape, Stroke, Vec2};
use vello_cpu::peniko::ImageSampler;
use vello_cpu::{Image, ImageSource, Pixmap, RenderContext, Resources};

use super::VideoFrame;
use super::cards::{lay, lengths};
use super::titles::{LARGEST, paint, paint_run, to_frame};
use crate::project::scene::SHORT;
use crate::project::{Align, CardLook, Color, LayerKind, LayerProp, MediaId, OnScreen, Paint, Posed, Scene, SceneLayer};

/// How long an arrowhead's sides are, in times the line's thickness.
const HEAD: f64 = 4.0;

/// How exactly curves are measured and drawn, in a scene's units.
const EXACT: f64 = 0.05;

enum Made {
    Nothing,
    Text(Box<Layout<usize>>),
    /// Laid out as it is drawn, as what it says changes.
    Counting,
    Path(BezPath),
    Picture(Arc<Pixmap>),
}

/// A scene made ready for a frame of some size.
pub struct LaidScene {
    scene: Scene,
    look: CardLook,
    frame: (f64, f64),
    made: Vec<Made>,
    /// Which layers are straight in it, and which in each group.
    inside: Vec<Vec<usize>>,
    top: Vec<usize>,
}

/// A moment of a scene. The same one draws the same picture.
#[derive(Clone, Debug, PartialEq)]
pub struct ScenePose {
    layers: Vec<Posed>,
    /// How solid all of it is.
    solid: f64,
}

/// `pictures` are the still images it uses; one that isn't there isn't drawn.
pub fn lay_out(scene: &Scene, look: &CardLook, pictures: &HashMap<MediaId, Arc<VideoFrame>>, frame: (u32, u32)) -> LaidScene {
    let frame = (f64::from(frame.0.max(1)), f64::from(frame.1.max(1)));
    let unit = frame.0.min(frame.1) / SHORT;
    let index: HashMap<&str, usize> = scene.layers.iter().enumerate().map(|(i, l)| (l.name.as_str(), i)).collect();
    let (mut inside, mut top) = (vec![Vec::new(); scene.layers.len()], Vec::new());
    for (i, layer) in scene.layers.iter().enumerate() {
        match layer.group.as_ref().and_then(|g| index.get(g.as_str())) {
            Some(&g) => inside[g].push(i),
            None => top.push(i),
        }
    }
    let make = |layer: &SceneLayer| match layer.kind {
        LayerKind::Text if layer.counts() => Made::Counting,
        LayerKind::Text => Made::Text(Box::new(write(layer, look, &layer.text))),
        LayerKind::Path => layer.outline().map_or(Made::Nothing, Made::Path),
        LayerKind::Picture => match layer.media.and_then(|m| pictures.get(&m)) {
            Some(picture) => {
                // As large as it gets, with what the groups it is in do.
                let mut scale = layer.most(LayerProp::Scale, layer.scale);
                let mut group = layer.group.as_deref();
                while let Some(g) = group.and_then(|g| index.get(g)) {
                    scale *= scene.layers[*g].most(LayerProp::Scale, scene.layers[*g].scale);
                    group = scene.layers[*g].group.as_deref();
                }
                let across = layer.most(LayerProp::Width, layer.width.unwrap_or(0.0));
                let down = layer.most(LayerProp::Height, layer.height.unwrap_or(0.0));
                let longest = across.max(down * picture.display_aspect).max(across / picture.display_aspect).max(down);
                Made::Picture(Arc::new(to_pixmap(picture, longest * scale * unit)))
            }
            None => Made::Nothing,
        },
        _ => Made::Nothing,
    };
    let made = scene.layers.iter().map(make).collect();
    LaidScene { scene: scene.clone(), look: look.clone(), frame, made, inside, top }
}

fn write(layer: &SceneLayer, look: &CardLook, text: &str) -> Layout<usize> {
    let alignment = match layer.align {
        Align::Left => Alignment::Left,
        Align::Center => Alignment::Center,
        Align::Right => Alignment::Right,
    };
    let whole = 0..text.len();
    let mut layout = lay(look, text, layer.size, f32::from(layer.weight), alignment, layer.width.unwrap_or(1e6), &[whole]);
    if layer.width.is_none() {
        // Only as wide as it is, a little over so that it stays on its line.
        let wide = layout.calculate_content_widths().max.ceil() + 1.0;
        layout.break_all_lines(Some(wide));
    }
    layout
}

impl LaidScene {
    pub fn pose(&self, on: OnScreen) -> ScenePose {
        let (_, fade) = lengths(self.scene.motion);
        // On screen for less than both take, it does each quicker.
        let sides = f64::from(u8::from(on.comes) + u8::from(on.goes));
        let fade = fade.min((on.since + on.until) / sides.max(1.0));
        let part = |there: bool, t: f64| if there && fade > 0.0 { (t / fade).clamp(0.0, 1.0) } else { 1.0 };
        let solid = part(on.comes, on.since) * part(on.goes, on.until);
        ScenePose { layers: self.scene.layers.iter().map(|l| l.posed(on.since)).collect(), solid }
    }

    /// The text that runs over the frame's edges `at` seconds after the start,
    /// by its layers' names.
    pub fn cut_off(&self, at: f64) -> Vec<&str> {
        let posed: Vec<Posed> = self.scene.layers.iter().map(|l| l.posed(at)).collect();
        let short = self.frame.0.min(self.frame.1);
        let (half_w, half_h) = (self.frame.0 / short * SHORT / 2.0, self.frame.1 / short * SHORT / 2.0);
        let mut found = Vec::new();
        let mut open: Vec<(usize, Affine)> = self.top.iter().map(|&i| (i, Affine::IDENTITY)).collect();
        while let Some((i, outer)) = open.pop() {
            let (layer, now) = (&self.scene.layers[i], &posed[i]);
            if layer.hidden || now.opacity <= 0.0 || now.scale <= 0.0 {
                continue;
            }
            let own = outer * placed(now);
            open.extend(self.inside[i].iter().map(|&inner| (inner, own)));
            let counting;
            let layout = match &self.made[i] {
                Made::Text(layout) => layout,
                Made::Counting => {
                    counting = write(layer, &self.look, &layer.says(now.number));
                    &counting
                }
                _ => continue,
            };
            let ink = layout.lines().map(|l| f64::from(l.metrics().advance)).fold(0.0, f64::max);
            let high = f64::from(layout.height());
            let left = match layer.align {
                Align::Left => 0.0,
                Align::Center => -ink / 2.0,
                Align::Right => -ink,
            };
            let on = own.transform_rect_bbox(Rect::new(left, -high / 2.0, left + ink, high / 2.0));
            if on.x0 < -half_w || on.x1 > half_w || on.y0 < -half_h || on.y1 > half_h {
                found.push((i, layer.name.as_str()));
            }
        }
        found.sort_unstable();
        found.into_iter().map(|(_, name)| name).collect()
    }

    /// Draws it with `density` pixels for each of the timeline's.
    pub fn draw(&self, pose: &ScenePose, density: f64) -> Arc<VideoFrame> {
        let (w, h) = self.frame;
        let density = density.min(LARGEST / w.max(h));
        let pixels = |v: f64| (v * density).round().clamp(1.0, LARGEST) as u16;
        let (width, height) = (pixels(w), pixels(h));
        let mut ctx = RenderContext::new(width, height);
        let mut resources = Resources::new();
        if pose.solid > 0.0 {
            // As one, so that what is behind doesn't show through it.
            if pose.solid < 1.0 {
                ctx.push_opacity_layer(pose.solid as f32);
            }
            if let Some(backdrop) = self.scene.backdrop {
                ctx.set_paint(paint(backdrop.color(&self.look)));
                ctx.fill_rect(&Rect::new(0.0, 0.0, width.into(), height.into()));
            }
            let (width, height) = (f64::from(width), f64::from(height));
            let units = Affine::translate((width / 2.0, height / 2.0)) * Affine::scale(width.min(height) / SHORT);
            for &i in &self.top {
                self.layer(&mut ctx, &mut resources, i, units, pose);
            }
            if pose.solid < 1.0 {
                ctx.pop_layer();
            }
        }
        ctx.flush();
        let mut pixmap = Pixmap::new(width, height);
        ctx.render(&mut pixmap, &mut resources);
        Arc::new(to_frame(pixmap.data_as_u8_slice(), width.into(), height.into(), Color::BLACK, true, w / h))
    }

    fn layer(&self, ctx: &mut RenderContext, resources: &mut Resources, i: usize, outer: Affine, pose: &ScenePose) {
        let (layer, at) = (&self.scene.layers[i], &pose.layers[i]);
        if layer.hidden || at.opacity <= 0.0 || at.scale <= 0.0 {
            return;
        }
        let own = outer * placed(at);
        let faint = at.opacity < 1.0;
        if faint {
            ctx.push_opacity_layer(at.opacity as f32);
        }
        ctx.set_transform(own);
        let (wide, high) = (at.width.unwrap_or(0.0), at.height.unwrap_or(0.0));
        let boxed = |w: f64, h: f64| Rect::new(-w / 2.0, -h / 2.0, w / 2.0, h / 2.0);
        let rounded = |r: Rect| RoundedRect::from_rect(r, layer.corner.min(r.width() / 2.0).min(r.height() / 2.0)).to_path(EXACT);
        match (&self.made[i], layer.kind) {
            (_, LayerKind::Group) => {
                for &inner in &self.inside[i] {
                    self.layer(ctx, resources, inner, own, pose);
                }
            }
            (Made::Text(layout), _) => self.words(ctx, resources, layer, layout),
            (Made::Counting, _) => self.words(ctx, resources, layer, &write(layer, &self.look, &layer.says(at.number))),
            (Made::Path(path), _) => self.shape(ctx, layer, path, at.drawn),
            (_, LayerKind::Rectangle) if wide > 0.0 && high > 0.0 => self.shape(ctx, layer, &rounded(boxed(wide, high)), at.drawn),
            (_, LayerKind::Ellipse) if wide > 0.0 && high > 0.0 => self.shape(ctx, layer, &Ellipse::from_rect(boxed(wide, high)).to_path(EXACT), at.drawn),
            (Made::Picture(pixmap), _) => {
                let (pw, ph) = (f64::from(pixmap.width()), f64::from(pixmap.height()));
                let (wide, high) = (at.width.unwrap_or(high * pw / ph), at.height.unwrap_or(wide * ph / pw));
                if wide > 0.0 && high > 0.0 {
                    let by = (wide / pw).max(high / ph);
                    let outline = rounded(boxed(wide, high));
                    ctx.set_paint(Image { image: ImageSource::Pixmap(pixmap.clone()), sampler: ImageSampler::default() });
                    ctx.set_paint_transform(Affine::scale(by) * Affine::translate((-pw / 2.0, -ph / 2.0)));
                    ctx.fill_path(&outline);
                    ctx.reset_paint_transform();
                    self.shape(ctx, layer, &outline, at.drawn);
                }
            }
            _ => {}
        }
        if faint {
            ctx.pop_layer();
        }
    }

    fn shape(&self, ctx: &mut RenderContext, layer: &SceneLayer, path: &BezPath, drawn: f64) {
        if let Some(fill) = layer.fill.filter(|_| layer.kind != LayerKind::Picture) {
            ctx.set_paint(paint(fill.color(&self.look)));
            ctx.fill_path(path);
        }
        let Some(stroke) = layer.stroke.filter(|_| drawn > 0.0 && layer.line > 0.0) else { return };
        ctx.set_paint(paint(stroke.color(&self.look)));
        ctx.set_stroke(Stroke::new(layer.line).with_caps(Cap::Round).with_join(Join::Round));
        if drawn >= 1.0 && !layer.arrow {
            ctx.stroke_path(path);
            return;
        }
        let mut part = first_part(path, drawn);
        if layer.arrow && layer.kind == LayerKind::Path {
            arrowhead(&mut part, HEAD * layer.line);
        }
        ctx.stroke_path(&part);
    }

    fn words(&self, ctx: &mut RenderContext, resources: &mut Resources, layer: &SceneLayer, layout: &Layout<usize>) {
        let width = layer.width.unwrap_or_else(|| layout.lines().map(|l| f64::from(l.metrics().advance)).fold(0.0, f64::max));
        let left = match layer.align {
            Align::Left => 0.0,
            Align::Center => -width / 2.0,
            Align::Right => -width,
        };
        // Without a width of its own it was given a little over, on the
        // side the letters aren't.
        let over = if layer.width.is_none() { f64::from(layout.calculate_content_widths().max.ceil()) + 1.0 - width } else { 0.0 };
        let left = left - match layer.align {
            Align::Left => 0.0,
            Align::Center => over / 2.0,
            Align::Right => over,
        };
        let from = (left as f32, -layout.height() / 2.0);
        for line in layout.lines() {
            for item in line.items() {
                let PositionedLayoutItem::GlyphRun(glyphs) = item else { continue };
                if let Some(stroke) = layer.stroke {
                    ctx.set_paint(paint(stroke.color(&self.look)));
                    paint_run(ctx, resources, &glyphs, from, Some(layer.line));
                }
                ctx.set_paint(paint(layer.fill.unwrap_or(Paint::Ink).color(&self.look)));
                paint_run(ctx, resources, &glyphs, from, None);
            }
        }
    }
}

/// From a layer's own place to that of what it is in.
fn placed(at: &Posed) -> Affine {
    Affine::translate((at.x, at.y)) * Affine::rotate(at.rotation.to_radians()) * Affine::scale(at.scale)
}

/// The first `part` of `path`, from 0 to 1, by length.
fn first_part(path: &BezPath, part: f64) -> BezPath {
    let segments: Vec<(PathSeg, f64)> = path.segments().map(|s| (s, s.arclen(EXACT))).collect();
    let mut left = part.clamp(0.0, 1.0) * segments.iter().map(|(_, l)| l).sum::<f64>();
    let mut out = BezPath::new();
    let mut end: Option<Point> = None;
    for (segment, length) in segments {
        if left <= 0.0 {
            break;
        }
        let segment = if length <= left { segment } else { segment.subsegment(0.0..segment.inv_arclen(left, EXACT)) };
        left -= length;
        if end != Some(segment.start()) {
            out.push(PathEl::MoveTo(segment.start()));
        }
        out.push(segment.as_path_el());
        end = Some(segment.end());
    }
    out
}

/// Two short lines back from the end of `path`.
fn arrowhead(path: &mut BezPath, length: f64) {
    let Some(last) = path.segments().last() else { return };
    let tip = last.end();
    let going = match last {
        PathSeg::Line(l) => l.p1 - l.p0,
        PathSeg::Quad(q) => q.deriv().eval(1.0).to_vec2(),
        PathSeg::Cubic(c) => c.deriv().eval(1.0).to_vec2(),
    };
    // A curve can stop dead at its end.
    let going = if going.hypot() > 1e-6 { going } else { tip - last.start() };
    if going.hypot() <= 1e-6 {
        return;
    }
    let back = -going.normalize() * length;
    let turned = |by: f64| {
        let (sin, cos) = by.sin_cos();
        tip + Vec2::new(back.x * cos - back.y * sin, back.x * sin + back.y * cos)
    };
    path.move_to(turned(0.6));
    path.line_to(tip);
    path.line_to(turned(-0.6));
}

/// `frame` as pixels to draw with, not much more than `longest` of them along
/// its longer side.
fn to_pixmap(frame: &VideoFrame, longest: f64) -> Pixmap {
    let [y, u, v] = &frame.planes;
    // With room to be drawn larger on a dense screen, and small enough for
    // what a pixmap holds.
    let most = (longest * 2.0).clamp(16.0, 4096.0);
    let step = (f64::from(y.width.max(y.height)) / most).max(1.0);
    let height = (f64::from(y.height) / step).round().max(1.0) as u32;
    // Pixels that aren't square are made so.
    let width = (f64::from(height) * frame.display_aspect).round().clamp(1.0, 8192.0) as u32;
    let (sx, sy) = (f64::from(y.width) / f64::from(width), f64::from(y.height) / f64::from(height));
    let (cx, cy) = (f64::from(u.width) / f64::from(y.width), f64::from(u.height) / f64::from(y.height));
    let mut pixmap = Pixmap::new(width as u16, height as u16);
    let bytes = pixmap.data_as_u8_slice_mut();
    for row in 0..height {
        let rows = span(row, sy, y.height);
        for column in 0..width {
            let columns = span(column, sx, y.width);
            let mut sum = [0.0f32; 4];
            let mut count = 0.0f32;
            for r in rows.clone() {
                for c in columns.clone() {
                    let luma = f32::from(y.data[(r * y.stride + c) as usize]);
                    let (r2, c2) = (((f64::from(r) * cy) as u32).min(u.height - 1), ((f64::from(c) * cx) as u32).min(u.width - 1));
                    let (cb, cr) = (f32::from(u.data[(r2 * u.stride + c2) as usize]), f32::from(v.data[(r2 * v.stride + c2) as usize]));
                    let a = frame.alpha.as_ref().map_or(1.0, |p| f32::from(p.data[(r * p.stride + c) as usize]) / 255.0);
                    let rgb = to_rgb(luma, cb, cr, frame.matrix, frame.full_range);
                    for (sum, c) in sum.iter_mut().zip([rgb[0] * a, rgb[1] * a, rgb[2] * a, 255.0 * a]) {
                        *sum += c;
                    }
                    count += 1.0;
                }
            }
            let i = ((row * width + column) * 4) as usize;
            for (byte, sum) in bytes[i..i + 4].iter_mut().zip(sum) {
                *byte = (sum / count).round() as u8;
            }
        }
    }
    pixmap.set_may_have_transparency(frame.alpha.is_some());
    pixmap
}

/// Which of `of` source pixels the `i`th of those `step` times as large is.
fn span(i: u32, step: f64, of: u32) -> std::ops::Range<u32> {
    let from = ((f64::from(i) * step) as u32).min(of - 1);
    let to = ((f64::from(i + 1) * step).ceil() as u32).clamp(from + 1, of);
    from..to
}

/// As the preview's shader has it, from 0 to 255.
fn to_rgb(y: f32, u: f32, v: f32, matrix: u32, full_range: bool) -> [f32; 3] {
    let (mut y, mut u, mut v) = (y, u - 127.5, v - 127.5);
    if !full_range {
        y = (y - 16.0) * (255.0 / 219.0);
        u *= 255.0 / 224.0;
        v *= 255.0 / 224.0;
    }
    let rgb = if matrix == 0 {
        [y + 1.5748 * v, y - 0.1873 * u - 0.4681 * v, y + 1.8556 * u]
    } else {
        [y + 1.402 * v, y - 0.344_136 * u - 0.714_136 * v, y + 1.772 * u]
    };
    rgb.map(|c| c.clamp(0.0, 255.0))
}
