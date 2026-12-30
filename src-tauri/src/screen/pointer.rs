//! Where the pointer was while the screen was recorded, and when it clicked:
//! a small text file beside the recording, a line for each. What is typed
//! isn't in it.
//!
//! Places are parts of the picture, from 0 to 1 across and down it, so they
//! hold at any size. They are outside that when the pointer was.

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

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Moment {
    /// Seconds into the recording.
    pub t: f64,
    pub x: f64,
    pub y: f64,
    /// What was pressed then, if this isn't only a move.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub click: Option<Button>,
}

#[derive(Serialize, Deserialize)]
struct Head {
    version: u32,
    width: u32,
    height: u32,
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
}

impl Log {
    /// Starts one at `path`, which mustn't exist, for pictures of this size.
    pub fn start(path: &Path, width: u32, height: u32) -> io::Result<Log> {
        let mut out = BufWriter::new(OpenOptions::new().write(true).create_new(true).open(path)?);
        line(&mut out, &Head { version: VERSION, width, height })?;
        out.flush()?;
        Ok(Log { out, last: None })
    }

    /// The pointer is here. Written if it has moved, or clicked.
    pub fn at(&mut self, t: f64, (x, y): (f64, f64), clicks: &[Button]) -> io::Result<()> {
        let round = |v: f64| (v * 1e5).round() / 1e5;
        let (t, x, y) = ((t * 1e3).round() / 1e3, round(x), round(y));
        if self.last != Some((x, y)) {
            self.last = Some((x, y));
            line(&mut self.out, &Moment { t, x, y, click: None })?;
        }
        for &button in clicks {
            line(&mut self.out, &Moment { t, x, y, click: Some(button) })?;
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
    let mut lines = BufReader::new(File::open(path)?).lines();
    let head: Option<Head> = lines.next().transpose()?.and_then(|l| serde_json::from_str(&l).ok());
    if head.is_none_or(|h| h.version != VERSION) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "not a pointer file this version can read"));
    }
    let mut moments = Vec::new();
    for l in lines {
        let Ok(moment) = serde_json::from_str(&l?) else { break };
        moments.push(moment);
    }
    Ok(moments)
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
