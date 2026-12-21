//! What agents saw in the footage, in their own words. Montague has no
//! vision model: an agent looks at frames, writes down what is on screen
//! over a stretch of a media file, and later sessions search those words
//! instead of looking again. Kept per file (by [`super::cache_key`], so an
//! edited file starts afresh) as JSON in a folder of their own.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// Longest description kept, in characters.
pub const MAX_TEXT: usize = 2000;
/// Most descriptions kept per file.
pub const MAX_PER_FILE: usize = 5000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Description {
    /// Media time, seconds.
    pub start: f64,
    pub end: f64,
    pub text: String,
    /// Who wrote it.
    pub author: String,
    /// Milliseconds since the Unix epoch.
    pub written: u64,
}

#[derive(Debug, PartialEq)]
pub enum DescribeError {
    /// Not a stretch of time: start must be at least 0 and before end.
    BadSpan,
    Empty,
    TooLong,
    Full,
    /// The file can't be read, so it has no key.
    Unreadable,
    Io(String),
}

impl std::fmt::Display for DescribeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DescribeError::BadSpan => f.write_str("start must be at least 0 and before end"),
            DescribeError::Empty => f.write_str("the description is empty"),
            DescribeError::TooLong => write!(f, "descriptions are at most {MAX_TEXT} characters"),
            DescribeError::Full => write!(f, "this file already has {MAX_PER_FILE} descriptions"),
            DescribeError::Unreadable => f.write_str("the media file can't be read"),
            DescribeError::Io(e) => f.write_str(e),
        }
    }
}

/// The descriptions, on disk in `dir` if there is one (in memory only
/// otherwise), and loaded as files are asked about.
#[derive(Default)]
pub struct Descriptions {
    dir: Option<PathBuf>,
    loaded: Mutex<HashMap<String, Vec<Description>>>,
}

impl Descriptions {
    pub fn in_dir(dir: PathBuf) -> Descriptions {
        Descriptions { dir: Some(dir), loaded: Mutex::default() }
    }

    fn file(&self, key: &str) -> Option<PathBuf> {
        self.dir.as_ref().map(|d| d.join(format!("{key}.json")))
    }

    /// Runs `f` on `media`'s descriptions, loading them first if need be.
    fn with<T>(&self, media: &Path, f: impl FnOnce(&str, &mut Vec<Description>) -> T) -> Option<T> {
        let key = super::cache_key(media)?;
        let mut loaded = self.loaded.lock().unwrap_or_else(|e| e.into_inner());
        let list = loaded.entry(key.clone()).or_insert_with(|| {
            self.file(&key)
                .and_then(|f| std::fs::read(f).ok())
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                .unwrap_or_default()
        });
        Some(f(&key, list))
    }

    /// Keeps what `author` saw in `media` from `start` to `end` (media time).
    /// A description of exactly the same stretch by the same author is
    /// replaced, so an agent can correct itself.
    pub fn describe(&self, media: &Path, start: f64, end: f64, text: &str, author: &str) -> Result<(), DescribeError> {
        if !(start.is_finite() && end.is_finite() && start >= 0.0 && end > start) {
            return Err(DescribeError::BadSpan);
        }
        let text = text.trim();
        if text.is_empty() {
            return Err(DescribeError::Empty);
        }
        if text.chars().count() > MAX_TEXT {
            return Err(DescribeError::TooLong);
        }
        let written = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
        let description = Description { start, end, text: text.to_string(), author: author.to_string(), written };
        self.with(media, |key, list| {
            let same = list.iter().position(|d| d.start == start && d.end == end && d.author == author);
            match same {
                Some(i) => list[i] = description,
                None if list.len() >= MAX_PER_FILE => return Err(DescribeError::Full),
                None => list.push(description),
            }
            list.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.end.total_cmp(&b.end)));
            self.save(key, list)
        })
        .ok_or(DescribeError::Unreadable)?
    }

    fn save(&self, key: &str, list: &[Description]) -> Result<(), DescribeError> {
        let Some(file) = self.file(key) else { return Ok(()) };
        let io = |e: std::io::Error| DescribeError::Io(e.to_string());
        std::fs::create_dir_all(file.parent().expect("a file in a folder")).map_err(io)?;
        let json = serde_json::to_vec_pretty(list).map_err(|e| DescribeError::Io(e.to_string()))?;
        let tmp = file.with_extension("json.tmp");
        std::fs::write(&tmp, json).map_err(io)?;
        std::fs::rename(&tmp, &file).map_err(io)
    }

    /// `media`'s descriptions that overlap `start`..`end`, in time order.
    pub fn between(&self, media: &Path, start: f64, end: f64) -> Vec<Description> {
        self.with(media, |_, list| list.iter().filter(|d| d.end > start && d.start < end).cloned().collect()).unwrap_or_default()
    }

    /// `media`'s descriptions containing every one of `words`, ignoring case.
    pub fn search(&self, media: &Path, words: &str) -> Vec<Description> {
        let wanted: Vec<String> = words.split_whitespace().map(str::to_lowercase).collect();
        if wanted.is_empty() {
            return Vec::new();
        }
        self.with(media, |_, list| {
            list.iter()
                .filter(|d| {
                    let text = d.text.to_lowercase();
                    wanted.iter().all(|w| text.contains(w.as_str()))
                })
                .cloned()
                .collect()
        })
        .unwrap_or_default()
    }
}
