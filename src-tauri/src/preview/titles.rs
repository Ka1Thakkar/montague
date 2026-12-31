//! Draws titles: lays the words out with Parley and paints them on the CPU
//! with Vello, into a frame with see-through parts that goes on screen like
//! any other layer. A title is drawn once and kept until it changes.

use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use parley::fontique::Blob;
use parley::{
    Alignment, AlignmentOptions, Brush, FontContext, FontFamily, FontFamilyName, FontStyle, FontWeight, GenericFamily, GlyphRun, Layout, LayoutContext, LineHeight, OverflowWrap,
    PositionedLayoutItem, StyleProperty,
};
use vello_cpu::color::{AlphaColor, Srgb};
use vello_cpu::kurbo::{Affine, Join, Rect, RoundedRect, Shape, Stroke};
use vello_cpu::{Glyph, Pixmap, RenderContext, Resources};

use super::{Plane, VideoFrame};
use crate::project::{Align, Color, Title};

/// How big the second line is next to the first.
const DETAIL: f32 = 0.6;

/// The most pixels a drawn title has across or down: what GPUs take.
pub(super) const LARGEST: f64 = 8192.0;

/// From this many pixels on, a drawing is converted in pieces side by side,
/// this many of them.
const SIDE_BY_SIDE: usize = 1 << 19;
const PIECES: usize = 4;

/// A title, drawn.
pub struct Drawn {
    pub frame: Arc<VideoFrame>,
    /// How big that frame is on screen, as parts of the timeline's frame.
    pub size: (f64, f64),
    /// How big the title's own box is, in the middle of that: without the
    /// room left around it for shadows and overhanging letters.
    pub inner: (f64, f64),
}

/// Part of a title's text in a colour of its own, such as the word being
/// said.
#[derive(Clone, Debug, PartialEq)]
pub struct Lit {
    /// Where it is in the text, in bytes.
    pub part: Range<usize>,
    pub color: Color,
}

/// How many pixels to draw a title with for each of the timeline's, when it
/// is placed at `scale`, so enlarging it doesn't blur it. In steps, so that
/// resizing it doesn't redraw it all the time.
pub fn density(scale: f64) -> f64 {
    if scale <= 1.0 {
        1.0
    } else if scale <= 2.0 {
        2.0
    } else {
        4.0
    }
}

pub(super) struct Fonts {
    pub fonts: FontContext,
    /// For titles, whose letters are lit or not.
    layouts: LayoutContext<bool>,
    /// For cards, whose letters each belong to a part.
    pub cards: LayoutContext<usize>,
}

/// The computer's fonts, listed the first time they are needed.
static FONTS: LazyLock<Mutex<Fonts>> = LazyLock::new(|| Mutex::new(Fonts { fonts: FontContext::new(), layouts: LayoutContext::new(), cards: LayoutContext::new() }));

pub(super) fn with_fonts<T>(f: impl FnOnce(&mut Fonts) -> T) -> T {
    f(&mut FONTS.lock().unwrap_or_else(|e| e.into_inner()))
}

/// The font families a title can use, by name.
pub fn families() -> Vec<String> {
    let mut names: Vec<String> = with_fonts(|f| f.fonts.collection.family_names().map(str::to_string).collect());
    // Names starting with a dot are the system's own, not for picking.
    names.retain(|n| !n.starts_with('.'));
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup();
    names
}

/// Counts changes to the fonts there are, as what was drawn with others has
/// to be drawn again.
static VERSION: AtomicU64 = AtomicU64::new(0);

pub(super) fn fonts_version() -> u64 {
    VERSION.load(Ordering::Acquire)
}

/// Makes these the fonts there are beside the computer's own.
pub fn set_added(files: impl IntoIterator<Item = Arc<Vec<u8>>>) {
    with_fonts(|f| {
        f.fonts.collection.clear();
        for file in files {
            f.fonts.collection.register_fonts(Blob::new(file), None);
        }
    });
    VERSION.fetch_add(1, Ordering::Release);
}

/// The file of one of the computer's fonts, if it has any.
#[cfg(test)]
pub fn any_font() -> Option<Vec<u8>> {
    with_fonts(|f| {
        let ids: Vec<_> = f.fonts.collection.family_ids().collect();
        // Not a collection of several: those are big, and share names.
        ids.into_iter().filter_map(|id| f.fonts.collection.family(id)?.default_font()?.load(None)).map(|b| b.data().to_vec()).find(|d| !d.starts_with(b"ttcf"))
    })
}

/// Where everything goes, in the timeline's pixels.
struct Plan {
    layout: Layout<bool>,
    /// The size of the letters.
    size: f64,
    /// The whole drawing.
    whole: (f64, f64),
    /// The title's own box, in the middle of it.
    inner: (f64, f64),
    /// Where the words start.
    origin: (f64, f64),
    /// What the background covers.
    behind: Option<Rect>,
}

fn plan(title: &Title, frame: (u32, u32), lit: Option<&Lit>) -> Plan {
    let (frame_w, frame_h) = (f64::from(frame.0), f64::from(frame.1));
    let size = title.size * frame_w.min(frame_h);
    let boxed = title.background.a > 0 && !title.fill;
    let pad = if boxed { (size * 0.4, size * 0.25) } else { (0.0, 0.0) };
    let width = (title.width * frame_w).max(1.0);
    let room = (width - 2.0 * pad.0).max(1.0);

    let mut text = title.text.clone();
    if !text.is_empty() && !title.detail.is_empty() {
        text.push('\n');
    }
    let second = text.len()..text.len() + title.detail.len();
    text.push_str(&title.detail);
    let mut layout = with_fonts(|f| {
        let mut builder = f.layouts.ranged_builder(&mut f.fonts, &text, 1.0, false);
        let own = [FontFamilyName::named(&title.font), GenericFamily::SansSerif.into()];
        let system = [GenericFamily::SystemUi.into(), GenericFamily::SansSerif.into()];
        let family: &[FontFamilyName] = if title.font.is_empty() { &system } else { &own };
        builder.push_default(StyleProperty::FontFamily(FontFamily::from(family)));
        builder.push_default(StyleProperty::FontSize(size as f32));
        builder.push_default(StyleProperty::FontWeight(FontWeight::new(f32::from(title.weight))));
        builder.push_default(StyleProperty::FontStyle(if title.italic { FontStyle::Italic } else { FontStyle::Normal }));
        builder.push_default(StyleProperty::LineHeight(LineHeight::FontSizeRelative(title.line_height as f32)));
        // A word too long for its line breaks rather than running out of it.
        builder.push_default(StyleProperty::OverflowWrap(OverflowWrap::Anywhere));
        if !second.is_empty() {
            builder.push(StyleProperty::FontSize(size as f32 * DETAIL), second.clone());
            builder.push(StyleProperty::FontWeight(FontWeight::new(f32::from(title.weight.min(400)))), second);
        }
        if let Some(lit) = lit {
            builder.push(StyleProperty::Brush(true), lit.part.clone());
        }
        builder.build(&text)
    });
    let alignment = match title.align {
        Align::Left => Alignment::Left,
        Align::Center => Alignment::Center,
        Align::Right => Alignment::Right,
    };
    // Takes effect as the lines are broken.
    layout.set_alignment(alignment, AlignmentOptions::default());
    layout.break_all_lines(Some(room as f32));

    let height = f64::from(layout.height()).max(1.0);
    let inner = if title.fill { (frame_w, frame_h) } else { (width, height + 2.0 * pad.1) };
    // Italics and some letters reach past their line's box.
    let blur = shadow_blur(size);
    let shadow = if title.shadow > 0.0 { 3.0 * blur + shadow_drop(size) } else { 0.0 };
    let bleed = if title.fill { 0.0 } else { size * (0.3 + title.outline_width) + shadow };
    let whole = if title.fill { inner } else { (even(inner.0 + 2.0 * bleed), even(inner.1 + 2.0 * bleed)) };
    let origin = (((whole.0 - room) / 2.0).round(), ((whole.1 - height) / 2.0).round());

    // The box goes round the words, not the whole width they may use.
    let across = layout.lines().filter(|l| l.metrics().advance > 0.0).fold(None, |across: Option<(f64, f64)>, l| {
        let m = l.metrics();
        let from = f64::from(m.offset);
        let to = from + f64::from(m.advance - m.hanging_advance);
        Some(across.map_or((from, to), |(a, b)| (a.min(from), b.max(to))))
    });
    let behind = if title.background.a == 0 {
        None
    } else if title.fill {
        Some(Rect::new(0.0, 0.0, whole.0, whole.1))
    } else {
        across.map(|(from, to)| Rect::new(origin.0 + from - pad.0, origin.1 - pad.1, origin.0 + to + pad.0, origin.1 + height + pad.1))
    };
    Plan { layout, size, whole, inner, origin, behind }
}

/// An even size keeps the middle, and so the letters, on whole pixels.
pub(super) fn even(v: f64) -> f64 {
    (v / 2.0).ceil() * 2.0
}

fn shadow_blur(size: f64) -> f64 {
    size * 0.07
}

fn shadow_drop(size: f64) -> f64 {
    size * 0.04
}

/// How big `title`'s box is in a frame of this size, as parts of it.
pub fn inner_size(title: &Title, frame: (u32, u32)) -> (f64, f64) {
    let inner = plan(title, frame, None).inner;
    (inner.0 / f64::from(frame.0), inner.1 / f64::from(frame.1))
}

/// Draws `title` for a timeline of this size in pixels, with `density`
/// pixels for each of the timeline's.
pub fn draw(title: &Title, frame: (u32, u32), density: f64) -> Drawn {
    draw_lit(title, frame, density, None)
}

/// The same, with part of its text `lit`.
pub fn draw_lit(title: &Title, frame: (u32, u32), density: f64, lit: Option<&Lit>) -> Drawn {
    let plan = plan(title, frame, lit);
    let (w, h) = plan.whole;
    let density = density.min(LARGEST / w.max(h));
    let pixels = |v: f64| (v * density).round().clamp(1.0, LARGEST) as u16;
    let (width, height) = (pixels(w), pixels(h));
    let scale = Affine::scale_non_uniform(f64::from(width) / w, f64::from(height) / h);

    let mut ctx = RenderContext::new(width, height);
    let mut resources = Resources::new();
    ctx.set_transform(scale);
    if let Some(behind) = plan.behind {
        ctx.set_paint(paint(title.background));
        if title.fill {
            ctx.fill_rect(&behind);
        } else {
            ctx.fill_path(&RoundedRect::from_rect(behind, plan.size * 0.12).to_path(0.1));
        }
    }
    let mut words = Words { ctx: &mut ctx, resources: &mut resources, plan: &plan };
    let outline = title.outline_width * plan.size;
    let outlined = outline > 0.0 && title.outline.a > 0;
    if title.shadow > 0.0 {
        words.shadow(title.shadow, outlined.then_some(outline));
    }
    if outlined {
        words.stroke(title.outline, outline);
    }
    words.fill(title.color, lit.map_or(title.color, |l| l.color));
    ctx.flush();
    let mut pixmap = Pixmap::new(width, height);
    ctx.render(&mut pixmap, &mut resources);

    // Where nothing is drawn, the colour drawn nearest, so that edges don't
    // pick up another when the picture is resized.
    let edge = if title.shadow > 0.0 {
        Color::BLACK
    } else if plan.behind.is_some() {
        title.background
    } else if outlined {
        title.outline
    } else {
        title.color
    };
    let size = (w / f64::from(frame.0), h / f64::from(frame.1));
    let inner = (plan.inner.0 / f64::from(frame.0), plan.inner.1 / f64::from(frame.1));
    let aspect = w / h;
    Drawn { frame: Arc::new(to_frame(pixmap.data_as_u8_slice(), width.into(), height.into(), edge, !title.solid(), aspect)), size, inner }
}

pub(super) fn paint(c: Color) -> AlphaColor<Srgb> {
    AlphaColor::from_rgba8(c.r, c.g, c.b, c.a)
}

/// Paints a title's words.
struct Words<'a> {
    ctx: &'a mut RenderContext,
    resources: &'a mut Resources,
    plan: &'a Plan,
}

impl Words<'_> {
    fn fill(&mut self, color: Color, lit: Color) {
        self.each_run(None, color, lit);
    }

    /// Around the letters, `width` out from their edges.
    fn stroke(&mut self, color: Color, width: f64) {
        self.each_run(Some(width), color, color);
    }

    fn shadow(&mut self, strength: f64, outline: Option<f64>) {
        use vello_cpu::filter_effects::{EdgeMode, Filter, FilterPrimitive};
        let black = Color { a: (strength * 255.0).round() as u8, ..Color::BLACK };
        let blur = FilterPrimitive::DropShadowOnly {
            dx: 0.0,
            dy: shadow_drop(self.plan.size) as f32,
            std_deviation: shadow_blur(self.plan.size) as f32,
            color: paint(black),
            edge_mode: EdgeMode::None,
        };
        self.ctx.push_filter_layer(Filter::from_primitive(blur));
        if let Some(width) = outline {
            self.stroke(Color::BLACK, width);
        }
        self.fill(Color::BLACK, Color::BLACK);
        self.ctx.pop_layer();
    }

    /// Paints the letters, or with `around`, a line that far out from their
    /// edges: in `color`, and those that are lit in `lit`.
    fn each_run(&mut self, around: Option<f64>, color: Color, lit: Color) {
        let (left, top) = (self.plan.origin.0 as f32, self.plan.origin.1 as f32);
        for line in self.plan.layout.lines() {
            for item in line.items() {
                let PositionedLayoutItem::GlyphRun(glyphs) = item else { continue };
                self.ctx.set_paint(paint(if glyphs.style().brush { lit } else { color }));
                paint_run(self.ctx, self.resources, &glyphs, (left, top), around);
            }
        }
    }
}

/// Paints some letters of a layout that starts at `from`, or with `around`,
/// a line that far out from their edges.
pub(super) fn paint_run<B: Brush>(ctx: &mut RenderContext, resources: &mut Resources, glyphs: &GlyphRun<B>, from: (f32, f32), around: Option<f64>) {
    let run = glyphs.run();
    let synthesis = run.synthesis();
    let coords: Vec<i16> = run.normalized_coords().iter().map(|c| c.to_bits()).collect();
    let at: Vec<Glyph> = glyphs.positioned_glyphs().map(|g| Glyph { id: g.id, x: g.x + from.0, y: g.y + from.1 }).collect();
    // A font with no bold of its own has its letters thickened, and one with
    // no italic has them slanted.
    let thicker = if synthesis.embolden() { f64::from(run.font_size()) * 0.015 } else { 0.0 };
    let slant = synthesis.skew().map(|degrees| Affine::skew(f64::from(degrees).to_radians().tan(), 0.0));
    let mut draw = |line: Option<f64>| {
        if let Some(width) = line {
            ctx.set_stroke(Stroke::new(width * 2.0).with_join(Join::Round));
        }
        let mut run = ctx.glyph_run(resources, run.font()).font_size(run.font_size()).normalized_coords(&coords).hint(false);
        if let Some(slant) = slant {
            run = run.glyph_transform(slant);
        }
        // A letter that can't be drawn is left blank.
        let _ = if line.is_some() { run.stroke_glyphs(at.iter().copied()) } else { run.fill_glyphs(at.iter().copied()) };
    };
    match around {
        Some(width) => draw(Some(width + thicker)),
        None => {
            draw(None);
            if thicker > 0.0 {
                draw(Some(thicker));
            }
        }
    }
}

/// Premultiplied RGBA as a full-range BT.709 frame. The colour is kept at
/// full size, unlike footage's, so coloured letters stay sharp.
pub(super) fn to_frame(rgba: &[u8], width: u32, height: u32, edge: Color, see_through: bool, display_aspect: f64) -> VideoFrame {
    let count = rgba.len() / 4;
    let [mut y, mut u, mut v] = [(); 3].map(|()| vec![0; count]);
    let mut alpha = vec![0; if see_through { count } else { 0 }];
    let convert = |r: f32, g: f32, b: f32| {
        let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let byte = |v: f32| v.round().clamp(0.0, 255.0) as u8;
        [byte(luma), byte((b - luma) / 1.8556 + 127.5), byte((r - luma) / 1.5748 + 127.5)]
    };
    let nothing = convert(edge.r.into(), edge.g.into(), edge.b.into());
    let part = |rgba: &[u8], y: &mut [u8], u: &mut [u8], v: &mut [u8], alpha: &mut [u8]| {
        // Neighbours are mostly alike, and converting is the slow part.
        let mut last = ([0u8; 4], nothing);
        for (((px, y), u), v) in rgba.as_chunks::<4>().0.iter().zip(y).zip(u).zip(v) {
            if *px != last.0 {
                let a = f32::from(px[3]);
                let whole = |c: u8| (f32::from(c) * 255.0 / a).min(255.0);
                last = (*px, if px[3] == 0 { nothing } else { convert(whole(px[0]), whole(px[1]), whole(px[2])) });
            }
            [*y, *u, *v] = last.1;
        }
        for (px, alpha) in rgba.as_chunks::<4>().0.iter().zip(alpha) {
            *alpha = px[3];
        }
    };
    // A large one in pieces side by side: a card is drawn for every frame
    // while it moves.
    let size = if count < SIDE_BY_SIDE { count.max(1) } else { count.div_ceil(PIECES) };
    std::thread::scope(|s| {
        let mut alphas = alpha.chunks_mut(size);
        let mut pieces = rgba.chunks(size * 4).zip(y.chunks_mut(size)).zip(u.chunks_mut(size)).zip(v.chunks_mut(size)).map(|(((px, y), u), v)| (px, y, u, v, alphas.next().unwrap_or_default()));
        let first = pieces.next();
        for (px, y, u, v, a) in pieces {
            s.spawn(|| part(px, y, u, v, a));
        }
        if let Some((px, y, u, v, a)) = first {
            part(px, y, u, v, a);
        }
    });
    let plane = |data| Plane { data, stride: width, width, height };
    VideoFrame { planes: [plane(y), plane(u), plane(v)], pts: 0.0, display_aspect, matrix: 0, full_range: true, alpha: see_through.then(|| plane(alpha)) }
}
