//! Draws cards: the template laid out for the frame's shape, then painted as
//! it is at one moment of coming on, staying or going off. Everything in a
//! picture follows from the card and that moment, so the preview and an
//! export draw the same.

use std::sync::Arc;

use parley::{
    Alignment, AlignmentOptions, FontFamily, FontFamilyName, FontWeight, GenericFamily, Layout, LineHeight, OverflowWrap, PositionedLayoutItem, StyleProperty,
};
use vello_cpu::kurbo::{Affine, Rect, RoundedRect, Shape};
use vello_cpu::{Pixmap, RenderContext, Resources};

use super::titles::{LARGEST, even, paint, paint_run, to_frame, with_fonts};
use super::VideoFrame;
use crate::project::{Card, Color, Motion, OnScreen, Template};

/// The look all cards have.
const INK: Color = Color::WHITE;
const PANEL: Color = Color::new(0x15, 0x18, 0x1e, 0xe6);
const ACCENT: Color = Color::new(0xff, 0xc8, 0x57, 255);
const SHADOW: Color = Color::new(0, 0, 0, 0x66);
/// How solid the smaller line is.
const DETAIL: f64 = 0.82;

/// Narrower for its height than this, a frame gets the tall layout.
const TALL: f64 = 0.8;

/// Seconds after the last word starts coming on that the first one did, at
/// most, however many there are.
const WORDS_SECS: f64 = 1.2;

/// How long one part takes to come on, and the whole card to go off,
/// seconds.
fn lengths(motion: Motion) -> (f64, f64) {
    match motion {
        Motion::Calm => (0.6, 0.4),
        Motion::Snappy => (0.32, 0.18),
        Motion::None => (0.0, 0.0),
    }
}

/// Some words, each with its own time to come on.
struct Words {
    /// Its brush is which part a letter belongs to.
    layout: Layout<usize>,
    /// Where they start in the drawing.
    at: (f64, f64),
    parts: Vec<Part>,
    /// How far they rise as they come on.
    rise: f64,
}

struct Part {
    delay: f64,
    color: Color,
    opacity: f64,
}

struct Panel {
    rect: Rect,
    radius: f64,
    /// How wide the coloured edge on its left is.
    edge: f64,
    /// How far it slides as it comes on.
    slide: f64,
}

/// A card laid out for a frame of some size, in its pixels.
pub struct Laid {
    frame: (f64, f64),
    /// The whole drawing: the card, in the middle, and room to move around
    /// it.
    whole: (f64, f64),
    inner: (f64, f64),
    /// Where the middle of it goes, from the frame's middle.
    home: (f64, f64),
    /// None covers the whole frame.
    panel: Option<Panel>,
    words: Vec<Words>,
    motion: Motion,
}

/// A moment of a card's time on screen. The same one draws the same picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    /// How far into coming on, seconds; no more than that takes.
    into: f64,
    /// How much of it there still is as it goes off, from 1 to 0.
    left: f64,
}

/// The card's own box in the frame when it isn't moved: how big it is, and
/// how far its middle is from the frame's, as parts of the frame.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
pub struct Place {
    pub width: f64,
    pub height: f64,
    pub x: f64,
    pub y: f64,
}

/// Lays out text whose letters belong to the parts `part` says.
fn lay(text: &str, size: f64, weight: f32, alignment: Alignment, width: f64, parts: &[std::ops::Range<usize>]) -> Layout<usize> {
    let mut layout = with_fonts(|f| {
        let mut builder = f.cards.ranged_builder(&mut f.fonts, text, 1.0, false);
        let system: [FontFamilyName; 2] = [GenericFamily::SystemUi.into(), GenericFamily::SansSerif.into()];
        builder.push_default(StyleProperty::FontFamily(FontFamily::from(&system[..])));
        builder.push_default(StyleProperty::FontSize(size as f32));
        builder.push_default(StyleProperty::FontWeight(FontWeight::new(weight)));
        builder.push_default(StyleProperty::LineHeight(LineHeight::FontSizeRelative(1.2)));
        builder.push_default(StyleProperty::OverflowWrap(OverflowWrap::BreakWord));
        for (i, part) in parts.iter().enumerate() {
            builder.push(StyleProperty::Brush(i), part.clone());
        }
        builder.build(text)
    });
    layout.set_alignment(alignment, AlignmentOptions::default());
    layout.break_all_lines(Some(width as f32));
    layout
}

/// The largest of ever smaller sizes at which what `make` lays out `fits`.
fn fitted<T>(make: impl Fn(f64) -> T, fits: impl Fn(&T) -> bool) -> T {
    let mut by = 1.0;
    loop {
        let made = make(by);
        if by < 0.05 || fits(&made) {
            return made;
        }
        by *= 0.94;
    }
}

fn widest_word(layout: &Layout<usize>) -> f64 {
    f64::from(layout.calculate_content_widths().min)
}

pub fn lay_out(card: &Card, frame: (u32, u32)) -> Laid {
    let frame = (f64::from(frame.0.max(1)), f64::from(frame.1.max(1)));
    match card.template {
        Template::Text => text(card, frame),
        Template::Name => name(card, frame),
    }
}

fn text(card: &Card, frame: (f64, f64)) -> Laid {
    let (w, h) = frame;
    let said = card.text.trim();
    // Each word is a part, with the space after it.
    let mut starts: Vec<usize> = Vec::new();
    let mut gap = true;
    for (i, c) in said.char_indices() {
        if gap && !c.is_whitespace() {
            starts.push(i);
        }
        gap = c.is_whitespace();
    }
    let count = starts.len();
    let ranges: Vec<_> = starts.iter().enumerate().map(|(i, &s)| s..starts.get(i + 1).copied().unwrap_or(said.len())).collect();
    // The second half stands out: after the first line break, or else half
    // of the words.
    let half = match said.find('\n') {
        Some(at) => starts.iter().filter(|&&s| s < at).count(),
        None => count.div_ceil(2),
    };
    let step = (WORDS_SECS / count.max(1) as f64).min(0.09);
    let parts = (0..count).map(|i| Part { delay: 0.15 + i as f64 * step, color: if i >= half { ACCENT } else { INK }, opacity: 1.0 }).collect();

    let room = 0.84 * w;
    let make = |by: f64| (0.12 * w.min(h) * by, lay(said, 0.12 * w.min(h) * by, 600.0, Alignment::Center, room, &ranges));
    let (size, mut layout) = fitted(make, |(_, l)| f64::from(l.height()) <= 0.8 * h && widest_word(l) <= room);
    // Lines of about the same length, rather than one word on the last: as
    // narrow as it goes without another line.
    let (lines, mut narrow, mut wide) = (layout.lines().count(), widest_word(&layout).min(room), room);
    if lines > 1 {
        for _ in 0..8 {
            let middle = (narrow + wide) / 2.0;
            layout.break_all_lines(Some(middle as f32));
            if layout.lines().count() > lines { narrow = middle } else { wide = middle }
        }
        layout = lay(said, size, 600.0, Alignment::Center, wide, &ranges);
    }
    let at = ((w - if lines > 1 { wide } else { room }) / 2.0, (h - f64::from(layout.height())) / 2.0);
    let words = vec![Words { layout, at, parts, rise: 0.06 * w.min(h) }];
    Laid { frame, whole: frame, inner: frame, home: (0.0, 0.0), panel: None, words, motion: card.motion }
}

fn name(card: &Card, frame: (f64, f64)) -> Laid {
    let (w, h) = frame;
    let short = w.min(h);
    let tall = w / h < TALL;
    // Low on the left; higher on a tall frame, whose bottom is covered with
    // buttons and text where shorts are watched.
    let (most, from_left, from_bottom) = if tall { (0.88, 0.06, 0.24) } else { (0.42, 0.06, 0.09) };
    let (large, small) = if tall { (0.076, 0.048) } else { (0.062, 0.037) };
    let (left, right, top, bottom) = (0.04 * short, 0.034 * short, 0.02 * short, 0.022 * short);
    let room = most * w - left - right;

    let lines = [(card.text.trim(), large, 600.0, 0.12, 1.0), (card.detail.trim(), small, 400.0, 0.24, DETAIL)];
    let make = |by: f64| -> Vec<(Layout<usize>, f64, f64)> {
        let shown = lines.iter().filter(|l| !l.0.is_empty());
        shown.map(|&(text, size, weight, delay, opacity)| (lay(text, size * short * by, weight, Alignment::Left, room, &[]), delay, opacity)).collect()
    };
    let high = |l: &[(Layout<usize>, f64, f64)]| l.iter().map(|(l, ..)| f64::from(l.height())).sum::<f64>();
    let laid = fitted(make, |l| {
        // On one line each if that takes no more than a little shrinking.
        let one = l.iter().all(|(l, ..)| l.lines().count() == 1);
        let size = l.iter().map(|(l, ..)| l.calculate_content_widths().max).fold(0.0, f32::max);
        let nearly = f64::from(size) <= room / 0.75;
        high(l) <= 0.4 * h && l.iter().all(|(l, ..)| widest_word(l) <= room) && (one || !nearly)
    });
    let across = laid.iter().flat_map(|(l, ..)| l.lines().map(|l| f64::from(l.metrics().advance - l.metrics().hanging_advance)).collect::<Vec<_>>()).fold(0.0, f64::max);
    let inner = (left + across + right, top + high(&laid) + bottom);
    // It slides in from the left, and has a soft shadow.
    let around = 0.1 * short;
    let whole = (even(inner.0 + 2.0 * around), even(inner.1 + 2.0 * around));
    let (x, y) = ((whole.0 - inner.0) / 2.0, (whole.1 - inner.1) / 2.0);
    let mut down = y + top;
    let words = laid
        .into_iter()
        .map(|(layout, delay, opacity)| {
            let at = (x + left, down);
            down += f64::from(layout.height());
            Words { layout, at, parts: vec![Part { delay, color: INK, opacity }], rise: 0.03 * short }
        })
        .collect();
    let panel = Panel { rect: Rect::new(x, y, x + inner.0, y + inner.1), radius: 0.016 * short, edge: 0.01 * short, slide: 0.08 * short };
    let home = (from_left * w + inner.0 / 2.0 - w / 2.0, h / 2.0 - from_bottom * h - inner.1 / 2.0);
    Laid { frame, whole, inner, home, panel: Some(panel), words, motion: card.motion }
}

impl Laid {
    pub fn place(&self) -> Place {
        let (w, h) = self.frame;
        Place { width: self.inner.0 / w, height: self.inner.1 / h, x: self.home.0 / w, y: self.home.1 / h }
    }

    /// How big the drawing is, as parts of the frame.
    pub fn size(&self) -> (f64, f64) {
        (self.whole.0 / self.frame.0, self.whole.1 / self.frame.1)
    }

    /// How it is at a moment. On screen for less than coming on and going
    /// off take, it does both quicker.
    pub fn pose(&self, on: OnScreen) -> Pose {
        let (part, off) = lengths(self.motion);
        let last = if self.motion == Motion::None { 0.0 } else { self.words.iter().flat_map(|w| &w.parts).map(|p| p.delay).fold(0.0, f64::max) };
        let whole = last + part;
        let takes = if on.comes { whole } else { 0.0 } + if on.goes { off } else { 0.0 };
        let pace = if takes > 0.0 { ((on.since + on.until) / takes).clamp(1e-3, 1.0) } else { 1.0 };
        Pose {
            into: if on.comes { (on.since / pace).min(whole) } else { whole },
            left: if on.goes && off > 0.0 { (on.until / (off * pace)).clamp(0.0, 1.0) } else { 1.0 },
        }
    }

    /// How solid a part that comes on after `delay` is, and how much of its
    /// way it has come: briefly past 1 when snappy.
    fn part(&self, pose: Pose, delay: f64) -> (f64, f64) {
        let (length, _) = lengths(self.motion);
        if length == 0.0 {
            return (1.0, 1.0);
        }
        // Forgiving of rounding, so that all of it arrives.
        let on = ((pose.into - delay) / length + 1e-9).clamp(0.0, 1.0);
        let back = on - 1.0;
        let moved = if self.motion == Motion::Snappy { 1.0 + 2.4 * back.powi(3) + 1.4 * back.powi(2) } else { 1.0 + back.powi(3) };
        ((on / 0.7).min(1.0), moved)
    }

    /// Draws it with `density` pixels for each of the timeline's.
    pub fn draw(&self, pose: Pose, density: f64) -> Arc<VideoFrame> {
        let (w, h) = self.whole;
        let density = density.min(LARGEST / w.max(h));
        let pixels = |v: f64| (v * density).round().clamp(1.0, LARGEST) as u16;
        let (width, height) = (pixels(w), pixels(h));
        let scale = Affine::scale_non_uniform(f64::from(width) / w, f64::from(height) / h);

        let mut ctx = RenderContext::new(width, height);
        let mut resources = Resources::new();
        let (solid, moved) = self.part(pose, 0.0);
        let faint = solid * pose.left;
        // Nothing to say is nothing to show, but for a plain frame.
        if faint > 0.0 && (self.panel.is_none() || !self.words.is_empty()) {
            // As one, so what is behind the words doesn't show through them.
            // Only while it is faint, as that takes twice as long.
            if faint < 1.0 {
                ctx.push_opacity_layer(faint as f32);
            }
            let slid = self.panel.as_ref().map_or(0.0, |p| (moved - 1.0) * p.slide);
            ctx.set_transform(scale * Affine::translate((slid, 0.0)));
            match &self.panel {
                None => {
                    ctx.set_paint(paint(PANEL));
                    ctx.fill_rect(&Rect::new(0.0, 0.0, w, h));
                }
                Some(p) => {
                    let short = self.frame.0.min(self.frame.1);
                    ctx.set_paint(paint(SHADOW));
                    ctx.fill_blurred_rounded_rect(&(p.rect + vello_cpu::kurbo::Vec2::new(0.0, 0.008 * short)), p.radius as f32, (0.015 * short) as f32);
                    let shape = RoundedRect::from_rect(p.rect, p.radius).to_path(0.1);
                    ctx.set_paint(paint(PANEL));
                    ctx.fill_path(&shape);
                    // Grows up from the bottom.
                    let up = p.rect.height() * moved.clamp(0.0, 1.0);
                    ctx.push_clip_path(&shape);
                    ctx.set_paint(paint(ACCENT));
                    ctx.fill_rect(&Rect::new(p.rect.x0, p.rect.y1 - up, p.rect.x0 + p.edge, p.rect.y1));
                    ctx.pop_clip();
                }
            }
            for words in &self.words {
                self.write(&mut ctx, &mut resources, words, pose);
            }
            if faint < 1.0 {
                ctx.pop_layer();
            }
        }
        ctx.flush();
        let mut pixmap = Pixmap::new(width, height);
        ctx.render(&mut pixmap, &mut resources);
        Arc::new(to_frame(pixmap.data_as_u8_slice(), width.into(), height.into(), Color::BLACK, true, w / h))
    }

    fn write(&self, ctx: &mut RenderContext, resources: &mut Resources, words: &Words, pose: Pose) {
        for line in words.layout.lines() {
            for item in line.items() {
                let PositionedLayoutItem::GlyphRun(glyphs) = item else { continue };
                let Some(part) = words.parts.get(glyphs.style().brush) else { continue };
                let (solid, moved) = self.part(pose, part.delay);
                let solid = solid * part.opacity;
                if solid <= 0.0 {
                    continue;
                }
                let at = (words.at.0 as f32, (words.at.1 + (1.0 - moved) * words.rise) as f32);
                if solid < 1.0 {
                    ctx.push_opacity_layer(solid as f32);
                }
                ctx.set_paint(paint(part.color));
                paint_run(ctx, resources, &glyphs, at, None);
                if solid < 1.0 {
                    ctx.pop_layer();
                }
            }
        }
    }
}
