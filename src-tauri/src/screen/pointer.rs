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
