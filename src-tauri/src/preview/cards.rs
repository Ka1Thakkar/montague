//! Draws cards: the template laid out for the frame's shape, then painted as
//! it is at one moment of coming on, staying or going off. Everything in a
//! picture follows from the card and that moment, so the preview and an
//! export draw the same.

use std::sync::Arc;

use parley::{
    Alignment, AlignmentOptions, FontFamily, FontFamilyName, FontWeight, GenericFamily, Layout, LineHeight, OverflowWrap, PositionedLayoutItem, StyleProperty,
};
use vello_cpu::kurbo::{Affine, BezPath, Circle, Point, Rect, RoundedRect, Shape, Stroke, Vec2};
use vello_cpu::peniko::Fill;
use vello_cpu::{Pixmap, RenderContext, Resources};

use super::titles::{LARGEST, even, paint, paint_run, to_frame, with_fonts};
use super::VideoFrame;
use crate::project::{Card, CardLook, CardStyle, Color, Crop, Motion, OnScreen, Placement, Template};

const SHADOW: Color = Color::new(0, 0, 0, 0x66);
const EDGE: Color = Color::new(0, 0, 0, 0x50);
/// By when, seconds, all that has no beat has started coming on, but for who
/// said a quote.
const HEADING_BY: f64 = 0.12;
/// How solid the smaller line is.
const DETAIL: f64 = 0.82;

/// Narrower for its height than this, a frame gets the tall layout.
const TALL: f64 = 0.8;

/// Seconds after the last word starts coming on that the first one did, at
/// most, however many there are.
const WORDS_SECS: f64 = 1.2;
/// The same for a quote, which lights up at about the pace it is read.
const QUOTE_SECS: f64 = 2.4;
/// How solid a quote's words are before they light up.
const UNLIT: f64 = 0.2;
/// Seconds from one point of a list to the next, and from the first to the
/// last at most.
const POINT_SECS: f64 = 0.45;
const POINTS_SECS: f64 = 3.0;
/// When the line of a callout grows out of its ring, seconds.
const LINE_DELAY: f64 = 0.2;
/// How much a photo grows while it is on screen.
const GROWS: f64 = 0.1;

/// How long one part takes to come on, and the whole card to go off,
/// seconds.
pub(super) fn lengths(motion: Motion) -> (f64, f64) {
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
    /// How solid it is before it comes on.
    unlit: f64,
}

impl Part {
    fn new(delay: f64, color: Color) -> Self {
        Self { delay, color, opacity: 1.0, unlit: 0.0 }
    }
}

struct Panel {
    rect: Rect,
    radius: f64,
    /// How wide the coloured edge on its left is.
    edge: f64,
    /// How far from its place it is as it starts coming on.
    from: Vec2,
}

/// A ring, and a line from its edge to what is said about it.
struct Ring {
    middle: Point,
    radius: f64,
    width: f64,
    line: Option<(Point, Point)>,
}

/// What comes on and goes off as one.
#[derive(Default)]
struct Group {
    delay: f64,
    /// Covers the whole frame behind the rest.
    backdrop: bool,
    ring: Option<Ring>,
    /// Not drawn without words on it.
    panel: Option<Panel>,
    words: Vec<Words>,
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
    groups: Vec<Group>,
    look: CardLook,
    motion: Motion,
    /// Some of it comes on at beats.
    timed: bool,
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
pub(super) fn lay(look: &CardLook, text: &str, size: f64, weight: f32, alignment: Alignment, width: f64, parts: &[std::ops::Range<usize>]) -> Layout<usize> {
    let mut layout = with_fonts(|f| {
        let mut builder = f.cards.ranged_builder(&mut f.fonts, text, 1.0, false);
        let family: [FontFamilyName; 2] = match (look.font.as_str(), look.style) {
            ("", CardStyle::Paper) => [FontFamilyName::named("Georgia"), GenericFamily::Serif.into()],
            ("", _) => [GenericFamily::SystemUi.into(), GenericFamily::SansSerif.into()],
            (own, _) => [FontFamilyName::named(own), GenericFamily::SansSerif.into()],
        };
        builder.push_default(StyleProperty::FontFamily(FontFamily::from(&family[..])));
        builder.push_default(StyleProperty::FontSize(size as f32));
        builder.push_default(StyleProperty::FontWeight(FontWeight::new(self::weight(look, weight))));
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

/// What stands out among the words.
fn mark(look: &CardLook) -> Color {
    if look.style == CardStyle::Bold { look.ink } else { look.accent }
}

/// The colour behind the words.
fn behind(look: &CardLook) -> Color {
    if look.style == CardStyle::Bold { look.accent } else { look.panel }
}

/// How heavy the letters are, where a clean card has them `weight`.
fn weight(look: &CardLook, weight: f32) -> f32 {
    match look.style {
        CardStyle::Clean => weight,
        CardStyle::Paper => weight.min(500.0),
        CardStyle::Bold => if weight < 500.0 { 600.0 } else { 800.0 },
        CardStyle::Plain => if weight < 500.0 { 500.0 } else { 700.0 },
    }
}

/// `look` is how the project's cards look, for one with no look of its own.
pub fn lay_out(card: &Card, look: &CardLook, frame: (u32, u32)) -> Laid {
    lay_out_timed(card, look, &[], frame)
}

/// The same, with its parts coming on at `beats`, seconds from its start (see
/// [`crate::project::Project::beat_times`]).
pub fn lay_out_timed(card: &Card, look: &CardLook, beats: &[Option<f64>], frame: (u32, u32)) -> Laid {
    let look = card.look.as_deref().unwrap_or(look);
    let frame = (f64::from(frame.0.max(1)), f64::from(frame.1.max(1)));
    let laid = match card.template {
        Template::Text => text(card, look, beats, frame),
        Template::Name => name(card, look, frame),
        Template::Link => link(card, look, frame),
        Template::Callout => callout(card, look, frame),
        Template::Quote => quote(card, look, beats, frame),
        Template::List => list(card, look, beats, frame),
        Template::Photo => photo(card, look, frame),
    };
    Laid { timed: beats.iter().any(Option::is_some), ..laid }
}

/// When each of `count` parts comes on: the ones with beats at theirs, and
/// the others evenly between those. With no beats the first comes on at
/// `first`, and the rest `step` after each other.
fn delays(count: usize, first: f64, step: f64, beats: &[Option<f64>]) -> Vec<f64> {
    let known: Vec<(usize, f64)> = beats.iter().take(count).enumerate().filter_map(|(i, b)| Some((i, (*b)?))).collect();
    let delay = |i: usize| {
        let after = known.partition_point(|&(k, _)| k <= i);
        let (before, after) = (after.checked_sub(1).map(|k| known[k]), known.get(after).copied());
        match (before, after) {
            (None, None) => first + i as f64 * step,
            (Some((k, t)), None) => t + (i - k) as f64 * step,
            (None, Some((k, t))) => first.min(t) + (t - first.min(t)) * i as f64 / k as f64,
            (Some((a, from)), Some((b, to))) => from + (to - from) * (i - a) as f64 / (b - a) as f64,
        }
    };
    (0..count).map(delay).collect()
}

/// `delay`, but nothing for a card that is there all at once, for what of it
/// has no beats.
fn unless_at_once(card: &Card, delay: f64) -> f64 {
    if card.motion == Motion::None { 0.0 } else { delay }
}

/// Where each word of `said` is, with the space after it.
fn each_word(said: &str) -> Vec<std::ops::Range<usize>> {
    let mut starts: Vec<usize> = Vec::new();
    let mut gap = true;
    for (i, c) in said.char_indices() {
        if gap && !c.is_whitespace() {
            starts.push(i);
        }
        gap = c.is_whitespace();
    }
    starts.iter().enumerate().map(|(i, &s)| s..starts.get(i + 1).copied().unwrap_or(said.len())).collect()
}

/// Makes `layout` as narrow as it can be without needing another line, so its lines are
/// about the same length, rather than one word on the last. Returns how
/// wide that is: `room` when it is one line.
fn balanced(layout: &mut Layout<usize>, room: f64) -> f64 {
    let (lines, mut narrow, mut wide) = (layout.lines().count(), widest_word(layout).min(room), room);
    if lines > 1 {
        for _ in 0..8 {
            let middle = (narrow + wide) / 2.0;
            layout.break_all_lines(Some(middle as f32));
            if layout.lines().count() > lines { narrow = middle } else { wide = middle }
        }
        layout.break_all_lines(Some(wide as f32));
    }
    wide
}

/// How far across the letters of `layout` go.
fn across(layout: &Layout<usize>) -> f64 {
    layout.lines().map(|l| f64::from(l.metrics().advance - l.metrics().hanging_advance)).fold(0.0, f64::max)
}

/// A line of text that may have to wrap. The size is a part of the frame's
/// shorter side.
struct Line<'a> {
    text: &'a str,
    size: f64,
    weight: f32,
    color: Color,
    opacity: f64,
    delay: f64,
}

/// Lines under each other, laid out as large as they fit.
struct Stack<'a> {
    /// Each, and how far in from the left it is.
    lines: Vec<(Layout<usize>, &'a Line<'a>, f64)>,
    width: f64,
    height: f64,
    short: f64,
}

impl<'a> Stack<'a> {
    /// Leaves out empty lines.
    fn new(look: &CardLook, lines: &'a [Line], alignment: Alignment, room: f64, highest: f64, short: f64) -> Self {
        let make = |by: f64| -> Vec<_> {
            let shown = lines.iter().filter(|l| !l.text.is_empty());
            shown.map(|l| (lay(look, l.text, l.size * short * by, l.weight, alignment, room, &[]), l, 0.0)).collect()
        };
        let high = |l: &[(Layout<usize>, &Line, f64)]| l.iter().map(|(l, ..)| f64::from(l.height())).sum::<f64>();
        let laid = fitted(make, |l| {
            // All on one line each, if that takes no more than a little
            // shrinking.
            let one = l.iter().all(|(l, ..)| l.lines().count() == 1);
            let nearly = l.iter().all(|(l, ..)| f64::from(l.calculate_content_widths().max) <= room / 0.75);
            high(l) <= highest && l.iter().all(|(l, ..)| widest_word(l) <= room) && (one || !nearly)
        });
        let width = laid.iter().map(|(l, ..)| across(l)).fold(0.0, f64::max);
        Self { height: high(&laid), lines: laid, width, short }
    }

    /// The same, with lines of about the same length where one had to wrap,
    /// each in the middle of the widest.
    fn centred(look: &CardLook, lines: &'a [Line], room: f64, highest: f64, short: f64) -> Self {
        let mut stack = Self::new(look, lines, Alignment::Center, room, highest, short);
        let wide = |l: &mut Layout<usize>| {
            if l.lines().count() > 1 {
                return balanced(l, room);
            }
            // A little over, so that it stays on its line.
            let wide = (across(l) + 1.0).min(room);
            l.break_all_lines(Some(wide as f32));
            wide
        };
        let widths: Vec<f64> = stack.lines.iter_mut().map(|(l, ..)| wide(l)).collect();
        stack.width = widths.iter().copied().fold(0.0, f64::max);
        for ((.., left), wide) in stack.lines.iter_mut().zip(widths) {
            *left = (stack.width - wide) / 2.0;
        }
        stack
    }

    /// The words, from `x` and `y` on.
    fn words(self, x: f64, mut y: f64) -> Vec<Words> {
        let rise = 0.03 * self.short;
        let place = |(layout, line, left): (Layout<usize>, &Line, f64)| {
            let at = (x + left, y);
            y += f64::from(layout.height());
            Words { layout, at, parts: vec![Part { opacity: line.opacity, ..Part::new(line.delay, line.color) }], rise }
        };
        self.lines.into_iter().map(place).collect()
    }
}

fn text(card: &Card, look: &CardLook, beats: &[Option<f64>], frame: (f64, f64)) -> Laid {
    let (w, h) = frame;
    let said = card.text.trim();
    let ranges = each_word(said);
    let count = ranges.len();
    // The second half stands out: after the first line break, or else half
    // of the words.
    let half = match said.find('\n') {
        Some(at) => ranges.iter().filter(|r| r.start < at).count(),
        None => count.div_ceil(2),
    };
    let step = (WORDS_SECS / count.max(1) as f64).min(0.09);
    let delays = delays(count, 0.15, step, beats).into_iter().enumerate();
    let parts = delays.map(|(i, delay)| Part::new(delay, if i >= half { mark(look) } else { look.ink })).collect();

    let room = 0.84 * w;
    let make = |by: f64| lay(look, said, 0.12 * w.min(h) * by, 600.0, Alignment::Center, room, &ranges);
    let mut layout = fitted(make, |l| f64::from(l.height()) <= 0.8 * h && widest_word(l) <= room);
    let wide = balanced(&mut layout, room);
    let at = ((w - wide) / 2.0, (h - f64::from(layout.height())) / 2.0);
    let words = vec![Words { layout, at, parts, rise: 0.06 * w.min(h) }];
    Laid::whole(card, look, frame, vec![Group { backdrop: true, words, ..Default::default() }])
}

/// How far a card is from the frame's bottom, as a part of its height. More
/// on a tall frame, whose bottom is covered with buttons and text where
/// shorts are watched.
fn from_bottom(tall: bool) -> f64 {
    if tall { 0.24 } else { 0.09 }
}

fn is_tall((w, h): (f64, f64)) -> bool {
    w / h < TALL
}

fn name(card: &Card, look: &CardLook, frame: (f64, f64)) -> Laid {
    let (w, h) = frame;
    let short = w.min(h);
    let tall = is_tall(frame);
    let (most, from_left) = (if tall { 0.88 } else { 0.42 }, 0.06);
    let (large, small) = if tall { (0.076, 0.048) } else { (0.062, 0.037) };
    let (left, right, top, bottom) = (0.04 * short, 0.034 * short, 0.02 * short, 0.022 * short);

    let lines = [
        Line { text: card.text.trim(), size: large, weight: 600.0, color: look.ink, opacity: 1.0, delay: 0.12 },
        Line { text: card.detail.trim(), size: small, weight: 400.0, color: look.ink, opacity: DETAIL, delay: 0.24 },
    ];
    let stack = Stack::new(look, &lines, Alignment::Left, most * w - left - right, 0.4 * h, short);
    let inner = (left + stack.width + right, top + stack.height + bottom);
    let home = (from_left * w + inner.0 / 2.0 - w / 2.0, h / 2.0 - from_bottom(tall) * h - inner.1 / 2.0);
    // It slides in from the left, and has a soft shadow.
    Laid::part(card, look, frame, inner, home, |x, y| {
        let panel = Panel { rect: Rect::new(x, y, x + inner.0, y + inner.1), radius: look.corner * short, edge: 0.01 * short, from: Vec2::new(-0.08 * short, 0.0) };
        vec![Group { panel: Some(panel), words: stack.words(x + left, y + top), ..Default::default() }]
    })
}

fn link(card: &Card, look: &CardLook, frame: (f64, f64)) -> Laid {
    let (w, h) = frame;
    let short = w.min(h);
    let tall = is_tall(frame);
    let (large, small) = if tall { (0.08, 0.048) } else { (0.064, 0.036) };
    let (side, end) = (0.06 * short, 0.024 * short);

    let lines = [
        Line { text: card.detail.trim(), size: small, weight: 400.0, color: look.ink, opacity: DETAIL, delay: 0.12 },
        Line { text: card.text.trim(), size: large, weight: 600.0, color: mark(look), opacity: 1.0, delay: 0.24 },
    ];
    let stack = Stack::centred(look, &lines, 0.88 * w - 2.0 * side, 0.4 * h, short);
    let inner = (stack.width + 2.0 * side, stack.height + 2.0 * end);
    let home = (0.0, h / 2.0 - from_bottom(tall) * h - inner.1 / 2.0);
    // Comes up from below.
    Laid::part(card, look, frame, inner, home, |x, y| {
        let panel = Panel { rect: Rect::new(x, y, x + inner.0, y + inner.1), radius: if look.style == CardStyle::Clean { 6.25 } else { 1.0 } * look.corner * short, edge: 0.0, from: Vec2::new(0.0, 0.08 * short) };
        vec![Group { panel: Some(panel), words: stack.words(x + side, y + end), ..Default::default() }]
    })
}

fn callout(card: &Card, look: &CardLook, frame: (f64, f64)) -> Laid {
    let (w, h) = frame;
    let short = w.min(h);
    // What is said is up on the right of the ring, or above it where there
    // is no room beside it.
    let beside = w / h >= 1.4;
    let radius = if is_tall(frame) { 0.31 } else if beside { 0.18 } else { 0.2 } * short;
    let width = 0.011 * short;
    let (side, end) = (0.03 * short, 0.018 * short);
    let (right, up) = (0.284 * short, 0.22 * short);
    let gap = 0.07 * short;
    let (room, highest) = if beside { (0.44 * w - right, 0.34 * h) } else { (0.88 * w, 0.44 * h - radius - gap) };

    let lines = [Line { text: card.text.trim(), size: if beside { 0.054 } else { 0.06 }, weight: 600.0, color: look.ink, opacity: 1.0, delay: 0.35 }];
    let stack = Stack::centred(look, &lines, room - 2.0 * side, highest - 2.0 * end, short);
    let said = !stack.lines.is_empty();
    // From the middle of the ring.
    let edge = radius + width / 2.0;
    let mut bounds = Rect::new(-edge, -edge, edge, edge);
    let (across, down) = (stack.width + 2.0 * side, stack.height + 2.0 * end);
    let label = if beside { Rect::new(right, -up - down / 2.0, right + across, -up + down / 2.0) } else { Rect::new(-across / 2.0, -radius - gap - down, across / 2.0, -radius - gap) };
    let line = if beside {
        let away = Vec2::new(right, -up);
        ((away * (radius / away.hypot())).to_point(), away.to_point())
    } else {
        (Point::new(0.0, -radius), Point::new(0.0, -radius - gap))
    };
    if said {
        bounds = bounds.union(label);
    }
    // The ring is in the middle of the frame.
    let home = bounds.center();
    Laid::part(card, look, frame, (bounds.width(), bounds.height()), (home.x, home.y), |x, y| {
        let middle = Point::new(x - bounds.x0, y - bounds.y0);
        let to = middle.to_vec2();
        let ring = Ring { middle, radius, width, line: said.then_some((line.0 + to, line.1 + to)) };
        let rect = label + to;
        let panel = Panel { rect, radius: look.corner * short, edge: 0.0, from: Vec2::new(0.0, 0.03 * short) };
        let words = stack.words(rect.x0 + side, rect.y0 + end);
        vec![Group { ring: Some(ring), ..Default::default() }, Group { delay: 0.3, panel: Some(panel), words, ..Default::default() }]
    })
}

fn quote(card: &Card, look: &CardLook, beats: &[Option<f64>], frame: (f64, f64)) -> Laid {
    let (w, h) = frame;
    let short = w.min(h);
    let tall = is_tall(frame);
    let (said, by) = (card.text.trim(), card.detail.trim());
    let by = if by.is_empty() { String::new() } else { format!("— {by}") };
    let pad = 0.055 * short;
    let room = if tall { 0.88 } else { 0.72 } * w - 2.0 * pad;
    let ranges = each_word(said);
    let gap = 0.024 * short;
    // The mark's own size, and how much of its line it takes up.
    let (sign, marked) = (0.2 * short, 0.075 * short);

    let make = |fit: f64| {
        let words = lay(look, said, 0.066 * short * fit, 500.0, Alignment::Left, room, &ranges);
        let who = lay(look, &by, if tall { 0.048 } else { 0.039 } * short * fit, 400.0, Alignment::Left, room, &[]);
        (words, who)
    };
    let high = |(words, who): &(Layout<usize>, Layout<usize>)| {
        let of = |text: &str, l: &Layout<usize>, over: f64| if text.is_empty() { 0.0 } else { over + f64::from(l.height()) };
        of(said, words, marked) + of(&by, who, if said.is_empty() { 0.0 } else { gap })
    };
    let laid = fitted(make, |l| high(l) <= 0.7 * h && widest_word(&l.0) <= room && widest_word(&l.1) <= room);
    let height = high(&laid);
    let (mut words, who) = laid;
    balanced(&mut words, room);
    let sign = lay(look, "“", sign, 700.0, Alignment::Left, room, &[]);
    let width = across(&words).max(across(&who)).max(across(&sign));
    let inner = (width + 2.0 * pad, height + 2.0 * pad);

    let step = (QUOTE_SECS / ranges.len().max(1) as f64).min(0.11);
    let delays = delays(ranges.len(), 0.3, step, beats);
    let last = delays.last().map_or(0.3, |d| d + step);
    Laid::part(card, look, frame, inner, (0.0, 0.0), |x, y| {
        let panel = Panel { rect: Rect::new(x, y, x + inner.0, y + inner.1), radius: look.corner * short, edge: 0.0, from: Vec2::new(0.0, 0.05 * short) };
        let mut group = Group { panel: Some(panel), ..Default::default() };
        let (x, mut down) = (x + pad, y + pad);
        if !said.is_empty() {
            // The mark is only at the top of its letter's height.
            let line = sign.lines().next().map_or(0.0, |l| f64::from(l.metrics().baseline));
            let top = down - line + 0.72 * 0.2 * short;
            group.words.push(Words { layout: sign, at: (x, top), parts: vec![Part::new(unless_at_once(card, 0.1), mark(look))], rise: 0.0 });
            down += marked;
            let parts = delays.iter().map(|&delay| Part { unlit: UNLIT, ..Part::new(delay, look.ink) }).collect();
            let height = f64::from(words.height());
            group.words.push(Words { layout: words, at: (x, down), parts, rise: 0.0 });
            down += height + gap;
        }
        if !by.is_empty() {
            group.words.push(Words { layout: who, at: (x, down), parts: vec![Part { opacity: DETAIL, ..Part::new(last, look.ink) }], rise: 0.02 * short });
        }
        vec![group]
    })
}

fn list(card: &Card, look: &CardLook, beats: &[Option<f64>], frame: (f64, f64)) -> Laid {
    let (w, h) = frame;
    let short = w.min(h);
    let tall = is_tall(frame);
    let points: Vec<&str> = card.text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let heading = card.detail.trim();
    let pad = 0.04 * short;
    let (room, highest) = if tall { (0.88 * w, 0.5 * h) } else { ((0.36 * w).max(0.55 * short), 0.82 * h) };
    let (room, highest) = (room - 2.0 * pad, highest - 2.0 * pad);
    let (size, small) = if tall { (0.058, 0.048) } else { (0.05, 0.042) };

    /// Everything of it, and how much is between.
    struct Points {
        heading: Option<Layout<usize>>,
        rows: Vec<(Layout<usize>, Layout<usize>)>,
        /// How far the points are from their numbers' left.
        indent: f64,
        gap: f64,
    }
    let make = |by: f64| {
        let size = size * short * by;
        let numbers: Vec<_> = (1..=points.len()).map(|i| lay(look, &i.to_string(), size, 600.0, Alignment::Left, room, &[])).collect();
        let indent = numbers.iter().map(across).fold(0.0, f64::max) + 0.45 * size;
        let rows = numbers.into_iter().zip(&points).map(|(n, p)| (n, lay(look, p, size, 500.0, Alignment::Left, (room - indent).max(1.0), &[]))).collect();
        let heading = (!heading.is_empty()).then(|| lay(look, heading, small * short * by, 600.0, Alignment::Left, room, &[]));
        Points { heading, rows, indent, gap: 0.35 * size }
    };
    let high = |p: &Points| {
        let parts = p.heading.iter().chain(p.rows.iter().map(|(_, l)| l));
        let (count, sum) = parts.fold((0, 0.0), |(n, sum), l| (n + 1, sum + f64::from(l.height())));
        sum + p.gap * f64::from((count - 1).max(0))
    };
    let laid = fitted(make, |p| high(p) <= highest && p.heading.iter().all(|l| widest_word(l) <= room) && p.rows.iter().all(|(_, l)| widest_word(l) <= room - p.indent));
    let width = laid.heading.iter().map(across).chain(laid.rows.iter().map(|(_, l)| laid.indent + across(l))).fold(0.0, f64::max);
    let inner = (width + 2.0 * pad, high(&laid) + 2.0 * pad);
    // On the right of a wide frame, coming from there, and low on a tall one.
    let home = if tall { (0.0, h / 2.0 - from_bottom(tall) * h - inner.1 / 2.0) } else { (w / 2.0 - 0.06 * w - inner.0 / 2.0, 0.0) };
    let from = if tall { Vec2::new(0.0, 0.08 * short) } else { Vec2::new(0.08 * short, 0.0) };
    let step = (POINTS_SECS / points.len().max(1) as f64).min(POINT_SECS);
    let delays = delays(points.len(), 0.4, step, beats);
    Laid::part(card, look, frame, inner, home, |x, y| {
        let panel = Panel { rect: Rect::new(x, y, x + inner.0, y + inner.1), radius: look.corner * short, edge: 0.0, from };
        let (x, mut down) = (x + pad, y + pad);
        let rise = 0.03 * short;
        let mut words = Vec::new();
        if let Some(layout) = laid.heading {
            let at = (x, down);
            down += f64::from(layout.height()) + laid.gap;
            words.push(Words { layout, at, parts: vec![Part::new(unless_at_once(card, 0.12), mark(look))], rise });
        }
        for ((number, point), delay) in laid.rows.into_iter().zip(delays) {
            let height = f64::from(point.height());
            words.push(Words { layout: number, at: (x, down), parts: vec![Part::new(delay, mark(look))], rise });
            words.push(Words { layout: point, at: (x + laid.indent, down), parts: vec![Part::new(delay, look.ink)], rise });
            down += height + laid.gap;
        }
        vec![Group { panel: Some(panel), words, ..Default::default() }]
    })
}

/// What a photo card has over its photo, which is a layer of its own.
fn photo(card: &Card, look: &CardLook, frame: (f64, f64)) -> Laid {
    let (w, h) = frame;
    let short = w.min(h);
    let tall = is_tall(frame);
    let (side, end) = (0.03 * short, 0.016 * short);
    let lines = [Line { text: card.text.trim(), size: if tall { 0.056 } else { 0.046 }, weight: 500.0, color: look.ink, opacity: 1.0, delay: 0.45 }];
    let stack = Stack::new(look, &lines, Alignment::Left, if tall { 0.88 } else { 0.6 } * w - 2.0 * side, 0.4 * h, short);
    let (x, y1) = (0.06 * w, h - from_bottom(tall) * h);
    let rect = Rect::new(x, y1 - stack.height - 2.0 * end, x + stack.width + 2.0 * side, y1);
    let panel = Panel { rect, radius: 0.75 * look.corner * short, edge: 0.0, from: Vec2::new(0.0, 0.03 * short) };
    let caption = Group { delay: 0.4, panel: Some(panel), words: stack.words(rect.x0 + side, rect.y0 + end), ..Default::default() };
    Laid::whole(card, look, frame, vec![Group { backdrop: card.picture.is_none(), ..Default::default() }, caption])
}

impl Laid {
    /// A card over the whole frame.
    fn whole(card: &Card, look: &CardLook, frame: (f64, f64), groups: Vec<Group>) -> Self {
        Self { frame, whole: frame, inner: frame, home: (0.0, 0.0), groups, look: look.clone(), motion: card.motion, timed: false }
    }

    /// A card of the size `inner`, with its middle at `home`. `make` is told
    /// where in the drawing its top left corner is.
    fn part(card: &Card, look: &CardLook, frame: (f64, f64), inner: (f64, f64), home: (f64, f64), make: impl FnOnce(f64, f64) -> Vec<Group>) -> Self {
        // To move in, and for shadows.
        let around = 0.14 * frame.0.min(frame.1);
        let whole = (even(inner.0 + 2.0 * around), even(inner.1 + 2.0 * around));
        let groups = make((whole.0 - inner.0) / 2.0, (whole.1 - inner.1) / 2.0);
        Self { frame, whole, inner, home, groups, look: look.clone(), motion: card.motion, timed: false }
    }

    /// Where a photo card's photo goes, of the shape `aspect`, when the card
    /// is placed at `card`: it fills the card, slowly growing, and what
    /// would be outside is cropped off.
    pub fn photo(&self, on: OnScreen, card: Placement, aspect: f64) -> Placement {
        let (solid, _) = self.come(self.pose(on), 0.0);
        let solid = solid * self.pose(on).left;
        let frame = self.frame.0 / self.frame.1;
        let time = on.since + on.until;
        let grown = if self.motion == Motion::None || time <= 0.0 { 1.0 } else { 1.0 + GROWS * on.since / time };
        // How big it is at a scale of 1, which fits it in the frame, and
        // then so that it fills it.
        let (w, h) = if aspect > frame { (1.0, frame / aspect) } else { (aspect / frame, 1.0) };
        let scale = grown / w.min(h);
        let (w, h) = (w * scale, h * scale);
        let side = |cropped: f64, size: f64| (size - 1.0) / 2.0 / size + cropped / size;
        let crop = Crop { left: side(card.crop.left, w), right: side(card.crop.right, w), top: side(card.crop.top, h), bottom: side(card.crop.bottom, h) };
        Placement { scale: card.scale * scale, opacity: card.opacity * solid, crop, ..card }
    }

    pub fn place(&self) -> Place {
        let (w, h) = self.frame;
        Place { width: self.inner.0 / w, height: self.inner.1 / h, x: self.home.0 / w, y: self.home.1 / h }
    }

    /// How big the drawing is, as parts of the frame.
    pub fn size(&self) -> (f64, f64) {
        (self.whole.0 / self.frame.0, self.whole.1 / self.frame.1)
    }

    fn delays(&self) -> impl Iterator<Item = f64> {
        let ring = |g: &Group| g.ring.is_some().then_some(LINE_DELAY);
        self.groups.iter().flat_map(move |g| std::iter::once(g.delay).chain(ring(g)).chain(g.words.iter().flat_map(|w| &w.parts).map(|p| p.delay)))
    }

    /// How it is at a moment. On screen for less than coming on and going
    /// off take, it does both quicker, but for what comes on at a beat.
    pub fn pose(&self, on: OnScreen) -> Pose {
        let (part, off) = lengths(self.motion);
        let last = if self.motion == Motion::None && !self.timed { 0.0 } else { self.delays().fold(0.0, f64::max) };
        let whole = last + part;
        if self.timed {
            // A transition brings it on whole, but for what waits for its
            // beat.
            let into = if on.comes { on.since } else { on.since.max(HEADING_BY + part) };
            let left = if on.goes && off > 0.0 { (on.until / off).clamp(0.0, 1.0) } else { 1.0 };
            return Pose { into: self.settled(into.min(whole)), left };
        }
        let takes = if on.comes { whole } else { 0.0 } + if on.goes { off } else { 0.0 };
        let pace = if takes > 0.0 { ((on.since + on.until) / takes).clamp(1e-3, 1.0) } else { 1.0 };
        Pose {
            into: self.settled(if on.comes { (on.since / pace).min(whole) } else { whole }),
            left: if on.goes && off > 0.0 { (on.until / (off * pace)).clamp(0.0, 1.0) } else { 1.0 },
        }
    }

    /// The earliest moment that looks like `into` does: while nothing is
    /// coming on, between two beats, that is when the last thing had. So it
    /// is only drawn again when something moves.
    fn settled(&self, into: f64) -> f64 {
        let (part, _) = lengths(self.motion);
        let mut from = 0.0f64;
        for delay in self.delays().filter(|&d| d <= into) {
            if delay + part > into {
                return into;
            }
            from = from.max(delay + part);
        }
        from
    }

    /// How solid something that comes on after `delay` is, and how much of its
    /// way it has come: briefly past 1 when snappy.
    fn come(&self, pose: Pose, delay: f64) -> (f64, f64) {
        let (length, _) = lengths(self.motion);
        if length == 0.0 {
            let there = if !self.timed || pose.into + 1e-9 >= delay { 1.0 } else { 0.0 };
            return (there, there);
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
        for group in &self.groups {
            let (solid, moved) = self.come(pose, group.delay);
            let faint = solid * pose.left;
            // Nothing to say is nothing to show.
            if faint <= 0.0 || (group.panel.is_some() && group.words.is_empty()) {
                continue;
            }
            // As one, so what is behind the words doesn't show through them.
            // Only while it is faint, as that takes twice as long.
            if faint < 1.0 {
                ctx.push_opacity_layer(faint as f32);
            }
            let off = group.panel.as_ref().map_or(Vec2::ZERO, |p| p.from * (1.0 - moved));
            ctx.set_transform(scale * Affine::translate(off));
            if group.backdrop {
                ctx.set_paint(paint(behind(&self.look)));
                ctx.fill_rect(&Rect::new(0.0, 0.0, w, h));
            }
            if let Some(ring) = &group.ring {
                self.ring(&mut ctx, ring, moved, self.come(pose, LINE_DELAY).1);
            }
            if let Some(p) = &group.panel {
                let short = self.frame.0.min(self.frame.1);
                let radius = p.radius.min(p.rect.width() / 2.0).min(p.rect.height() / 2.0);
                let shape = RoundedRect::from_rect(p.rect, radius).to_path(0.1);
                if matches!(self.look.style, CardStyle::Clean | CardStyle::Paper) {
                    // Only round the panel: below it the shadow can't be seen, and
                    // a large one takes longer than all the rest.
                    let mut round = p.rect.inflate(0.1 * short, 0.1 * short).to_path(0.1);
                    round.extend(RoundedRect::from_rect(p.rect.inset(-0.002 * short), radius).path_elements(0.1));
                    ctx.set_fill_rule(Fill::EvenOdd);
                    ctx.push_clip_path(&round);
                    ctx.set_fill_rule(Fill::NonZero);
                    ctx.set_paint(paint(SHADOW));
                    ctx.fill_blurred_rounded_rect(&(p.rect + Vec2::new(0.0, 0.008 * short)), radius as f32, (0.015 * short) as f32);
                    ctx.pop_clip();
                }
                if self.look.style != CardStyle::Plain {
                    ctx.set_paint(paint(behind(&self.look)));
                    ctx.fill_path(&shape);
                }
                if p.edge > 0.0 {
                    // Grows up from the bottom.
                    let up = p.rect.height() * moved.clamp(0.0, 1.0);
                    ctx.push_clip_path(&shape);
                    ctx.set_paint(paint(mark(&self.look)));
                    ctx.fill_rect(&Rect::new(p.rect.x0, p.rect.y1 - up, p.rect.x0 + p.edge, p.rect.y1));
                    ctx.pop_clip();
                }
            }
            for words in &group.words {
                self.write(&mut ctx, &mut resources, words, pose, self.look.style == CardStyle::Plain && !group.backdrop);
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

    /// The ring closes in on what it is round, then its line grows out of it.
    fn ring(&self, ctx: &mut RenderContext, ring: &Ring, moved: f64, grown: f64) {
        let mut path: BezPath = Circle::new(ring.middle, ring.radius * (1.4 - 0.4 * moved)).to_path(0.1);
        if let Some((from, to)) = ring.line.filter(|_| grown > 0.0) {
            path.move_to(from);
            path.line_to(from.lerp(to, grown.min(1.0)));
        }
        // With a dark edge, to be seen on what is as light as it is.
        for (color, width) in [(SHADOW, 1.6), (self.look.accent, 1.0)] {
            ctx.set_paint(paint(color));
            ctx.set_stroke(Stroke::new(ring.width * width));
            ctx.stroke_path(&path);
        }
    }

    /// With nothing behind them, `bare` words get a dark edge that fades
    /// outwards, to be seen on anything.
    fn write(&self, ctx: &mut RenderContext, resources: &mut Resources, words: &Words, pose: Pose, bare: bool) {
        for line in words.layout.lines() {
            for item in line.items() {
                let PositionedLayoutItem::GlyphRun(glyphs) = item else { continue };
                let Some(part) = words.parts.get(glyphs.style().brush) else { continue };
                let (solid, moved) = self.come(pose, part.delay);
                let solid = (part.unlit + (1.0 - part.unlit) * solid) * part.opacity;
                if solid <= 0.0 {
                    continue;
                }
                let at = (words.at.0 as f32, (words.at.1 + (1.0 - moved) * words.rise) as f32);
                // Most of a quote is unlit for most of its coming on, and as
                // many layers would take too long.
                let layer = solid < 1.0 && part.unlit == 0.0;
                if layer {
                    ctx.push_opacity_layer(solid as f32);
                }
                let faded = |c: Color| if layer { c } else { Color { a: (f64::from(c.a) * solid).round() as u8, ..c } };
                if bare {
                    // A large quote mark needs no more of it than the words do.
                    let size = f64::from(glyphs.run().font_size()).min(0.07 * self.frame.0.min(self.frame.1));
                    ctx.set_paint(paint(faded(EDGE)));
                    for width in [0.08, 0.035] {
                        paint_run(ctx, resources, &glyphs, at, Some(width * size));
                    }
                }
                let color = faded(part.color);
                ctx.set_paint(paint(color));
                paint_run(ctx, resources, &glyphs, at, None);
                if layer {
                    ctx.pop_layer();
                }
            }
        }
    }
}
