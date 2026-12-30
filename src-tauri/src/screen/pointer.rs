//! Where the pointer was while the screen was recorded, and when it clicked:
//! a small text file beside the recording, a line for each. What is typed
//! isn't in it.
//!
//! Places are parts of the picture, from 0 to 1 across and down it, so they
//! hold at any size. They are outside that when the pointer was.
//!
//! The picture itself is without the pointer, which is drawn from this.

use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const VERSION: u32 = 1;

/// Moves closer together than this are one, seconds.
const PAUSE: f64 = 0.35;
/// The most of the end that is for reaching for Stop, seconds.
const LONGEST_REACH: f64 = 4.0;

/// Where a recording's pointer file is. A video with one was recorded here.
pub fn beside(recording: &Path) -> PathBuf {
    recording.with_extension("pointer.jsonl")
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Button {
    Left,
    Right,
}

/// What the pointer looks like.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Shape {
    /// Also for one of an app's own.
    #[default]
    Arrow,
    Text,
    Hand,
    Grab,
    Cross,
    /// For making something wider, and taller.
    Across,
    Down,
    /// As while typing.
    Hidden,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Moment {
    /// Seconds into the recording.
    pub t: f64,
    pub x: f64,
    pub y: f64,
    /// What was pressed then, if this isn't only a move.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub click: Option<Button>,
    /// What it looks like from then on, if that changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<Shape>,
}

#[derive(Serialize, Deserialize)]
struct Head {
    version: u32,
    width: u32,
    height: u32,
    /// How large a point of the screen is, as a part of the picture's height,
    /// where the picture is without the pointer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    point: Option<f64>,
}

/// Where what is recorded is on the screen, in points: `x`, `y`, width and
/// height, and where that is in the picture, in parts of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub screen: [f64; 4],
    pub picture: [f64; 4],
}

impl Area {
    /// The place in the picture of a point on the screen.
    pub fn place(&self, (x, y): (f64, f64)) -> Option<(f64, f64)> {
        let along = |v: f64, i: usize| {
            let (from, size) = (self.screen[i], self.screen[i + 2]);
            (size > 0.0).then(|| self.picture[i] + (v - from) / size * self.picture[i + 2])
        };
        Some((along(x, 0)?, along(y, 1)?))
    }
}

/// The file while it is written.
pub struct Log {
    out: BufWriter<File>,
    last: Option<(f64, f64)>,
    shape: Shape,
}

impl Log {
    /// Starts one at `path`, which mustn't exist, for pictures of this size
    /// without the pointer, in which a point of the screen is `point` of the
    /// height. With none, the pointer is in them.
    pub fn start(path: &Path, width: u32, height: u32, point: Option<f64>) -> io::Result<Log> {
        let mut out = BufWriter::new(OpenOptions::new().write(true).create_new(true).open(path)?);
        line(&mut out, &Head { version: VERSION, width, height, point })?;
        out.flush()?;
        Ok(Log { out, last: None, shape: Shape::default() })
    }

    /// The pointer is here, and looks like this if that is known. Written if
    /// it has moved, changed, or clicked.
    pub fn at(&mut self, t: f64, (x, y): (f64, f64), clicks: &[Button], shape: Option<Shape>) -> io::Result<()> {
        let round = |v: f64| (v * 1e5).round() / 1e5;
        let (t, x, y) = ((t * 1e3).round() / 1e3, round(x), round(y));
        let shape = shape.filter(|s| *s != self.shape);
        if self.last != Some((x, y)) || shape.is_some() {
            self.last = Some((x, y));
            self.shape = shape.unwrap_or(self.shape);
            line(&mut self.out, &Moment { t, x, y, click: None, shape })?;
        }
        for &button in clicks {
            line(&mut self.out, &Moment { t, x, y, click: Some(button), shape: None })?;
        }
        Ok(())
    }

    pub fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

fn line(out: &mut impl Write, value: &impl Serialize) -> io::Result<()> {
    serde_json::to_writer(&mut *out, value)?;
    out.write_all(b"\n")
}

/// All that is in the file at `path`, in order. A last line cut short by a
/// crash is left out.
pub fn read(path: &Path) -> io::Result<Vec<Moment>> {
    Ok(read_all(path)?.1)
}

/// Whether the pointer was left out of `recording`, so it is to be drawn.
pub fn left_out(recording: &Path) -> bool {
    begin(&beside(recording)).is_ok_and(|(head, _)| head.point.is_some())
}

fn begin(path: &Path) -> io::Result<(Head, impl Iterator<Item = io::Result<String>>)> {
    let mut lines = BufReader::new(File::open(path)?).lines();
    let head: Option<Head> = lines.next().transpose()?.and_then(|l| serde_json::from_str(&l).ok());
    match head.filter(|h| h.version == VERSION) {
        Some(head) => Ok((head, lines)),
        None => Err(io::Error::new(io::ErrorKind::InvalidData, "not a pointer file this version can read")),
    }
}

fn read_all(path: &Path) -> io::Result<(Head, Vec<Moment>)> {
    let (head, lines) = begin(path)?;
    let mut moments = Vec::new();
    for l in lines {
        let Ok(moment) = serde_json::from_str(&l?) else { break };
        moments.push(moment);
    }
    Ok((head, moments))
}

/// Where a recording's pointer went, for moving a zoom along with it: with
/// each small move and sharp turn smoothed away.
pub struct Trail(Vec<(f64, f64)>);

impl Trail {
    /// Places kept for each second.
    const RATE: f64 = 30.0;
    /// How much to either side of a moment is averaged for it, twice over,
    /// seconds.
    const REACH: f64 = 0.6;
    /// Longer than any recording, seconds.
    const LONGEST: f64 = 24.0 * 3600.0;

    /// The one through `moments`, which are in order.
    pub fn of(moments: &[Moment]) -> Trail {
        let end = moments.last().map_or(0.0, |m| m.t.clamp(0.0, Self::LONGEST));
        let count = if moments.is_empty() { 0 } else { (end * Self::RATE) as usize + 1 };
        let mut next = 0;
        let places = (0..count).map(|i| {
            // It stays where it was last seen.
            while next + 1 < moments.len() && moments[next + 1].t <= i as f64 / Self::RATE {
                next += 1;
            }
            (moments[next].x.clamp(0.0, 1.0), moments[next].y.clamp(0.0, 1.0))
        });
        let places: Vec<_> = places.collect();
        Trail(averaged(&averaged(&places)))
    }

    /// The place at second `t`, or at the end nearest it.
    pub fn at(&self, t: f64) -> Option<(f64, f64)> {
        let last = self.0.len().checked_sub(1)?;
        let at = (t * Self::RATE).clamp(0.0, last as f64);
        let (i, part) = (at as usize, at.fract());
        let (a, b) = (self.0[i], self.0[(i + 1).min(last)]);
        Some((a.0 + (b.0 - a.0) * part, a.1 + (b.1 - a.1) * part))
    }
}

/// Where the pointer is to be drawn over a recording that is without it.
pub struct Track {
    moments: Vec<Moment>,
    /// As in the file's head.
    pub point: f64,
    /// Which of `moments` are clicks, and which change how it looks.
    clicks: Vec<usize>,
    shapes: Vec<usize>,
}

/// The pointer at one moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Seen {
    pub at: (f64, f64),
    pub shape: Shape,
    /// How long it has rested for, and is still to rest, seconds.
    pub rested: f64,
    pub rests: f64,
}

impl Track {
    /// How far to either side of a moment smoothing looks, at the most,
    /// seconds.
    const REACH: f64 = 0.3;
    /// Places looked at to either side.
    const LOOKS: i32 = 16;
    /// Moments further apart than this have a rest between them, seconds.
    const APART: f64 = 0.05;

    pub fn new(moments: Vec<Moment>, point: f64) -> Option<Track> {
        if moments.is_empty() || !(point > 0.0 && point.is_finite()) {
            return None;
        }
        let which = |of: &dyn Fn(&Moment) -> bool| (0..moments.len()).filter(|&i| of(&moments[i])).collect();
        Some(Track { clicks: which(&|m| m.click.is_some()), shapes: which(&|m| m.shape.is_some()), moments, point })
    }

    /// The last of `moments` by second `t`.
    fn by(&self, t: f64) -> usize {
        self.moments.partition_point(|m| m.t <= t).saturating_sub(1)
    }

    /// Where it really was at second `t`.
    pub fn really(&self, t: f64) -> (f64, f64) {
        let i = self.by(t);
        let m = self.moments[i];
        match self.moments.get(i + 1) {
            Some(n) if t > m.t && n.t - m.t <= Self::APART => {
                let part = (t - m.t) / (n.t - m.t);
                (m.x + (n.x - m.x) * part, m.y + (n.y - m.y) * part)
            }
            _ => (m.x, m.y),
        }
    }

    /// Where to draw it at second `t`, `smooth` from 0 to 1; `None` where it
    /// is out of the picture or hidden.
    pub fn at(&self, t: f64, smooth: f64) -> Option<Seen> {
        let real = self.really(t);
        let shape = self.shapes[..self.shapes.partition_point(|&i| self.moments[i].t <= t)].last().and_then(|&i| self.moments[i].shape).unwrap_or_default();
        let inside = |v: f64| (0.0..=1.0).contains(&v);
        if !inside(real.0) || !inside(real.1) || shape == Shape::Hidden {
            return None;
        }
        let i = self.by(t);
        let (rested, rests) = (t - self.moments[i].t, self.moments.get(i + 1).map_or(f64::INFINITY, |n| n.t - t));
        Some(Seen { at: self.smoothed(t, real, smooth * Self::REACH), shape, rested, rests })
    }

    fn smoothed(&self, t: f64, real: (f64, f64), reach: f64) -> (f64, f64) {
        if reach < 1e-3 {
            return real;
        }
        let (mut sum, mut all) = ((0.0, 0.0), 0.0);
        for i in -Self::LOOKS..=Self::LOOKS {
            let off = f64::from(i) / f64::from(Self::LOOKS + 1);
            let weight = 1.0 - off.abs();
            let at = self.really(t + off * reach);
            sum = (sum.0 + at.0 * weight, sum.1 + at.1 * weight);
            all += weight;
        }
        // The nearer to a click, the nearer to where it really was.
        let next = self.clicks.partition_point(|&i| self.moments[i].t <= t);
        let near = [next.checked_sub(1), Some(next)].into_iter().flatten().filter_map(|i| self.clicks.get(i)).map(|&i| (self.moments[i].t - t).abs()).fold(f64::INFINITY, f64::min);
        let on = (1.0 - near / reach).clamp(0.0, 1.0);
        let on = on * on * (3.0 - 2.0 * on);
        let mix = |even: f64, real: f64| even / all + (real - even / all) * on;
        (mix(sum.0, real.0), mix(sum.1, real.1))
    }

    /// The clicks in the `within` seconds up to `t`: how long ago each was,
    /// and where.
    pub fn clicked(&self, t: f64, within: f64) -> impl Iterator<Item = (f64, (f64, f64))> + '_ {
        let to = self.clicks.partition_point(|&i| self.moments[i].t <= t);
        self.clicks[..to].iter().rev().map(move |&i| (t - self.moments[i].t, (self.moments[i].x, self.moments[i].y))).take_while(move |(ago, _)| *ago < within)
    }
}

/// What the file beside a recording says.
pub struct Pointer {
    pub trail: Trail,
    /// None where it is in the picture already.
    pub drawn: Option<Track>,
}

impl Pointer {
    /// That of `recording`, if it has one.
    pub fn of(recording: &Path) -> Option<Pointer> {
        let (head, moments) = read_all(&beside(recording)).ok()?;
        Some(Pointer { trail: Trail::of(&moments), drawn: head.point.and_then(|p| Track::new(moments, p)) })
    }
}

/// Each place averaged with those near it. Past its ends, it goes on as it
/// starts and ends.
fn averaged(places: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let reach = (Trail::REACH * Trail::RATE) as isize;
    let at = |i: isize| places[i.clamp(0, places.len() as isize - 1) as usize];
    let mut sum = (0.0, 0.0);
    let mut out = Vec::with_capacity(places.len());
    for i in 0..places.len() as isize {
        if i == 0 {
            sum = (-reach..=reach).map(at).fold(sum, |s, p| (s.0 + p.0, s.1 + p.1));
        } else {
            let (new, old) = (at(i + reach), at(i - reach - 1));
            sum = (sum.0 + new.0 - old.0, sum.1 + new.1 - old.1);
        }
        let count = (2 * reach + 1) as f64;
        out.push((sum.0 / count, sum.1 / count));
    }
    out
}

/// When the pointer set off for Stop, for a recording stopped with a click at
/// `end`: the start of its last move without a pause.
pub fn set_off(moments: &[Moment], end: f64) -> f64 {
    let mut from = end;
    for m in moments.iter().rev().filter(|m| m.t <= end) {
        // A click before the last one was part of what was shown.
        if from - m.t > PAUSE || end - m.t > LONGEST_REACH || (m.click.is_some() && end - m.t > PAUSE) {
            break;
        }
        from = m.t;
    }
    from
}
