//! Subtitles from what is said: the words heard on the timeline, broken into
//! lines. Each line is a title on the subtitles track that remembers which
//! speech it puts in words, in the media's own time. So when the cut changes,
//! the lines it left alone stay exactly as they are, and words the user put
//! right stay right in the lines that are made again.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::keys::Prop;
use super::model::{Clip, ClipId, Level, MediaId, Placement, Project, Settings, Track, TrackKind};
use super::session::Edit;
use super::time::{Rate, Time};
use super::title::{Color, Title};
use crate::index::transcript::{Transcript, Word, normalise};

/// How the lines of a subtitles track look. They all look the same.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Subtitles {
    /// Its words are each line's own.
    pub title: Title,
    #[serde(default)]
    pub placement: Placement,
    /// Each word takes the accent colour of the project's look as it is said.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub colour_words: bool,
    /// Speech whose lines were deleted, so it doesn't get them again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<Stretch>,
}

/// Part of a media file, in its own time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stretch {
    pub media: MediaId,
    pub from: Time,
    pub to: Time,
}

/// A word as it was heard. Written as a list, as there are many.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "(MediaId, Time, String)", from = "(MediaId, Time, String)")]
pub struct SaidWord {
    pub media: MediaId,
    /// When it starts, in the media's own time.
    pub at: Time,
    /// As the transcript has it, whatever the line says now.
    pub text: String,
}

impl From<SaidWord> for (MediaId, Time, String) {
    fn from(w: SaidWord) -> Self {
        (w.media, w.at, w.text)
    }
}

impl From<(MediaId, Time, String)> for SaidWord {
    fn from((media, at, text): (MediaId, Time, String)) -> Self {
        Self { media, at, text }
    }
}

/// The speech a subtitle puts in words.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Spoken {
    /// In the order it is heard; several where it goes on across a cut.
    pub parts: Vec<Stretch>,
    /// The user put its words right, so they aren't the transcript's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fixed: bool,
    /// The user moved or trimmed it, so it needn't match the speech exactly.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub timed: bool,
    /// Its words, in the order they are heard. None in lines made before
    /// they were kept, until [`missing_words`] finds them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub words: Vec<SaidWord>,
}

impl Spoken {
    pub(super) fn map_media(self, f: &dyn Fn(MediaId) -> MediaId) -> Self {
        let words = self.words.into_iter().map(|w| SaidWord { media: f(w.media), ..w }).collect();
        Self { parts: self.parts.into_iter().map(|p| Stretch { media: f(p.media), ..p }).collect(), words, ..self }
    }

    /// What is said before and after the moment `at` of `media`, when it is
    /// in this speech; or else `through` of the way through it.
    pub(super) fn split(&self, at: Option<(MediaId, Time)>, through: f64) -> (Self, Self) {
        let held = at.and_then(|(media, t)| self.parts.iter().position(|p| p.media == media && p.from <= t && t <= p.to).map(|i| (i, t)));
        let (i, t) = held.unwrap_or_else(|| {
            let total: i64 = self.parts.iter().map(|p| (p.to - p.from).0).sum();
            let mut left = (total as f64 * through) as i64;
            for (i, p) in self.parts.iter().enumerate() {
                let length = (p.to - p.from).0;
                if left <= length {
                    return (i, p.from + Time(left));
                }
                left -= length;
            }
            (self.parts.len(), Time::ZERO)
        });
        let (mut head, mut tail) = (self.parts[..i.min(self.parts.len())].to_vec(), self.parts[i.min(self.parts.len())..].to_vec());
        if let Some(first) = tail.first_mut() {
            head.push(Stretch { to: t, ..*first });
            first.from = t;
        }
        head.retain(|p| p.from < p.to);
        tail.retain(|p| p.from < p.to);
        let (before, after) = self.words.iter().cloned().partition(|w| head.iter().any(|p| p.media == w.media && p.from <= w.at && w.at < p.to));
        (Self { parts: head, words: before, ..self.clone() }, Self { parts: tail, words: after, ..self.clone() })
    }
}

impl Subtitles {
    /// The look new subtitles start with, for a frame of this shape.
    pub fn new(settings: &Settings) -> Self {
        let tall = Shape::of(settings) == Shape::Tall;
        let title = Title {
            size: if tall { 0.06 } else { 0.05 },
            weight: if tall { 700 } else { 600 },
            width: if tall { 0.85 } else { 0.8 },
            background: Color::new(0, 0, 0, 0xa6),
            ..Title::default()
        };
        // Clear of what the apps for vertical video put along the bottom.
        let placement = Placement { y: if tall { 0.25 } else { 0.39 }, ..Placement::default() };
        Self { title, placement, colour_words: tall, skipped: Vec::new() }
    }

    pub(super) fn valid(&self) -> bool {
        self.title.valid() && self.title.text.is_empty() && self.title.detail.is_empty() && self.placement.valid()
    }

    pub(super) fn map_media(self, f: &dyn Fn(MediaId) -> MediaId) -> Self {
        Self { skipped: self.skipped.into_iter().map(|p| Stretch { media: f(p.media), ..p }).collect(), ..self }
    }
}

impl Project {
    /// The track the subtitles are on.
    pub fn subtitles(&self) -> Option<(&Track, &Subtitles)> {
        self.tracks.iter().find_map(|t| Some((t, t.subtitles.as_ref()?)))
    }

    /// When the words of the subtitle `line` are said, in timeline time, and
    /// which part of its text each is. They follow the cut, and words the
    /// user put right go with those they replaced. One no longer heard under
    /// the line is left out.
    pub fn words_said(&self, line: &Clip) -> Vec<(Time, Range<usize>)> {
        let (Some(spoken), Some(title)) = (&line.spoken, &line.title) else { return Vec::new() };
        let text = title.text.as_str();
        let now: Vec<&str> = text.split_whitespace().collect();
        let place = |w: &str| w.as_ptr() as usize - text.as_ptr() as usize;
        let said: Vec<&str> = spoken.words.iter().map(|w| w.text.as_str()).collect();
        let under: Vec<&Clip> = self.tracks.iter().flat_map(|t| &t.clips).filter(|c| !c.is_drawn() && c.start < line.end() && c.end() > line.start).collect();
        let trim = Time::from_secs_f64(TRIMMED);
        let when = |word: &SaidWord, from: Time| {
            let there = || under.iter().filter(|c| c.media == word.media);
            let heard = there().any(|c| c.sound);
            let starts = there().filter(|c| c.sound || !heard).filter_map(|c| {
                let cut = !c.speed.reversed() && word.at < c.source_in && c.source_in - word.at < trim;
                if cut { Some(c.start) } else { c.shows_at(word.at) }
            });
            starts.filter(|&t| t >= from && t < line.end()).min()
        };
        let mut out: Vec<(Time, Range<usize>)> = Vec::new();
        let mut next = 0;
        for (word, is) in spoken.words.iter().zip(line_up(&said, &now)) {
            let count = is.split_whitespace().count();
            let Some((first, last)) = now[next..next + count].first().zip(now[next..next + count].last()) else { continue };
            next += count;
            if let Some(at) = when(word, out.last().map_or(Time(i64::MIN), |l| l.0)) {
                out.push((at, place(first)..place(last) + last.len()));
            }
        }
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    Wide,
    Square,
    Tall,
}

impl Shape {
    fn of(s: &Settings) -> Self {
        match f64::from(s.width) / f64::from(s.height) {
            a if a >= 1.2 => Self::Wide,
            a if a < 0.8 => Self::Tall,
            _ => Self::Square,
        }
    }

    /// The most characters in a row.
    fn row(self) -> usize {
        match self {
            Self::Wide => 42,
            Self::Square => 30,
            Self::Tall => 20,
        }
    }
}

/// The most rows in a line.
const ROWS: usize = 2;
/// The longest a line stays, seconds, and the shortest, when there is room.
const LONGEST: f64 = 6.5;
const SHORTEST: f64 = 1.0;
/// How long a line stays once its words are said, seconds.
const LINGER: f64 = 0.3;
/// Nothing said for this long always ends a line, seconds.
const PAUSE: f64 = 0.8;
/// A gap between lines shorter than this only flickers, seconds.
const FLICKER: f64 = 0.3;

/// A word with less than this cut off its start is still heard, seconds.
const TRIMMED: f64 = 0.25;

/// Transcripts by the media they are of.
pub type Transcripts = HashMap<MediaId, Arc<Transcript>>;

/// A line to add. Times are timeline seconds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NewLine {
    pub start: f64,
    pub end: f64,
    pub text: String,
    #[serde(default)]
    pub spoken: Option<Spoken>,
}

/// What brings the subtitles in line with what is heard.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Update {
    pub add: Vec<NewLine>,
    /// Lines whose speech was cut or moved.
    pub remove: Vec<ClipId>,
    /// Lines to end sooner, making room: when, in timeline seconds.
    pub ends: Vec<(ClipId, f64)>,
    /// Speech the user took the words of out of a line that is made again.
    pub skip: Vec<Stretch>,
}

impl Update {
    pub fn is_empty(&self) -> bool {
        self.add.is_empty() && self.remove.is_empty()
    }

    /// The edit that does it.
    pub fn edit(self, fresh: bool) -> Edit {
        Edit::Subtitles { add: self.add, remove: self.remove, ends: self.ends, skip: self.skip, fresh }
    }
}

/// Which word: its media, and which of its transcript's.
pub(super) type Which = (MediaId, usize);

/// A word where it is heard, in timeline seconds.
#[derive(Clone, Debug)]
pub(super) struct Heard {
    pub(super) which: Which,
    pub(super) start: f64,
    pub(super) end: f64,
    /// Where it is in the media.
    pub(super) from: Time,
    to: Time,
}

impl Heard {
    fn middle(&self) -> f64 {
        (self.start + self.end) / 2.0
    }
}

/// The words of `t`, without what isn't speech, such as "[Music]". Each with
/// which of all its words it is.
fn speech(t: &Transcript) -> Vec<(usize, &Word)> {
    let mut out = Vec::new();
    let mut i = 0;
    for s in &t.segments {
        let text = s.text.trim();
        let wrapped = |a: char, b: char| text.starts_with(a) && text.ends_with(b);
        let sound = wrapped('[', ']') || wrapped('(', ')') || wrapped('*', '*') || !text.chars().any(char::is_alphanumeric);
        for w in &s.words {
            if !sound {
                out.push((i, w));
            }
            i += 1;
        }
    }
    out
}

/// The transcripts' words, to look up.
pub(super) struct Words<'a> {
    all: HashMap<MediaId, Vec<&'a Word>>,
    speech: HashMap<MediaId, Vec<(usize, &'a Word)>>,
}

impl<'a> Words<'a> {
    pub(super) fn new(transcripts: &'a Transcripts) -> Self {
        Self { all: transcripts.iter().map(|(&id, t)| (id, t.words().collect())).collect(), speech: transcripts.iter().map(|(&id, t)| (id, speech(t))).collect() }
    }

    pub(super) fn text(&self, (media, i): Which) -> &'a str {
        self.all.get(&media).and_then(|w| w.get(i)).map_or("", |w| w.text.as_str())
    }

    /// Those of `media` with their middles from `from` up to `to`, seconds.
    fn between(&self, media: MediaId, from: f64, to: f64) -> Option<&[(usize, &'a Word)]> {
        let words = self.speech.get(&media)?;
        let before = |t: f64| words.partition_point(|(_, w)| (w.start + w.end) / 2.0 < t);
        Some(&words[before(from)..before(to).max(before(from))])
    }

    /// The words `spoken` is of. None when a transcript isn't there to say.
    fn of(&self, spoken: &Spoken, project: &Project) -> Option<Vec<Which>> {
        let mut out = Vec::new();
        for p in &spoken.parts {
            match self.between(p.media, p.from.as_secs_f64(), p.to.as_secs_f64()) {
                Some(words) => out.extend(words.iter().map(|&(i, _)| (p.media, i))),
                None if project.media.contains_key(&p.media) => return None,
                None => {}
            }
        }
        Some(out)
    }
}

/// Whether what is said in `c` can be made out.
pub(super) fn speaks(project: &Project, t: &Track, c: &Clip) -> bool {
    !t.muted && (t.kind == TrackKind::Audio || c.sound) && project.has_sound(c) && !c.speed.reversed() && (c.keys.has(Prop::Gain) || c.level.gain > Level::SILENT)
}

/// The media whose sound is on the timeline.
pub fn media_heard(project: &Project) -> BTreeSet<MediaId> {
    project.tracks.iter().flat_map(|t| t.clips.iter().filter(move |c| speaks(project, t, c))).map(|c| c.media).collect()
}

/// The words heard from each track, the track with the most first: that is
/// who is talking, when others play at the same time.
pub(super) fn heard(project: &Project, words: &Words) -> Vec<Vec<Heard>> {
    let mut voices: Vec<Vec<Heard>> = Vec::new();
    for track in &project.tracks {
        let mut voice = Vec::new();
        for c in track.clips.iter().filter(|c| speaks(project, track, c)) {
            let (start, times) = (c.start.as_secs_f64(), c.speed.factor().abs());
            let (from, to) = (c.source_in.as_secs_f64(), c.source_out().as_secs_f64());
            for &(i, w) in words.between(c.media, from, to).unwrap_or_default() {
                let (a, b) = (w.start.max(from), w.end.min(to));
                voice.push(Heard {
                    which: (c.media, i),
                    start: start + (a - from) / times,
                    end: start + (b - from) / times,
                    from: Time::from_secs_f64(a),
                    to: Time::from_secs_f64(b),
                });
            }
        }
        if !voice.is_empty() {
            voices.push(voice);
        }
    }
    voices.sort_by_key(|v| std::cmp::Reverse(v.len()));
    voices
}

/// What each word heard became where the user put it right: nothing, or
/// several words.
fn corrections(track: Option<&Track>, project: &Project, words: &Words) -> HashMap<Which, String> {
    let mut out = HashMap::new();
    for clip in track.into_iter().flat_map(|t| &t.clips) {
        let (Some(spoken), Some(title)) = (&clip.spoken, &clip.title) else { continue };
        let Some(of) = Some(spoken).filter(|s| s.fixed).and_then(|s| words.of(s, project)) else { continue };
        let said: Vec<&str> = of.iter().map(|&w| words.text(w)).collect();
        let now: Vec<&str> = title.text.split_whitespace().collect();
        for (w, (was, is)) in of.iter().zip(said.iter().zip(line_up(&said, &now))) {
            if **was != is {
                out.insert(*w, is);
            }
        }
    }
    out
}

/// `now` shared out over the words `said`, those that are the same going to
/// their own.
fn line_up(said: &[&str], now: &[&str]) -> Vec<String> {
    let mut out = vec![String::new(); said.len()];
    if said.is_empty() {
        return out;
    }
    let (a, b): (Vec<String>, Vec<String>) = (said.iter().map(|w| normalise(w)).collect(), now.iter().map(|w| normalise(w)).collect());
    // The longest run of words in common, from each place on.
    let mut common = vec![vec![0u32; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            common[i][j] = if a[i] == b[j] { common[i + 1][j + 1] + 1 } else { common[i + 1][j].max(common[i][j + 1]) };
        }
    }
    let mut give = |i: usize, words: &[&str]| {
        let at: &mut String = &mut out[i.min(said.len() - 1)];
        for w in words {
            if !at.is_empty() {
                at.push(' ');
            }
            at.push_str(w);
        }
    };
    let (mut i, mut j) = (0, 0);
    loop {
        // What was replaced, up to the next they share.
        let (from_i, from_j) = (i, j);
        while i < a.len() && j < b.len() && a[i] != b[j] {
            if common[i + 1][j] >= common[i][j + 1] { i += 1 } else { j += 1 }
        }
        if i == a.len() || j == b.len() {
            (i, j) = (a.len(), b.len());
        }
        let (gone, new) = (i - from_i, &now[from_j..j]);
        if gone == 0 {
            // Only added to: they go with the word before.
            give(from_i.saturating_sub(1), new);
        } else {
            for (n, w) in new.iter().enumerate() {
                give(from_i + n * gone / new.len(), &[w]);
            }
        }
        if i == a.len() {
            break;
        }
        give(i, &[now[j]]);
        (i, j) = (i + 1, j + 1);
    }
    out
}

/// What would bring the subtitles in line with the cut. With `fresh`, as if
/// there were none yet.
pub fn update(project: &Project, transcripts: &Transcripts, fresh: bool) -> Update {
    let rate = project.settings.rate;
    let slack = 2.0 * rate.frame().as_secs_f64();
    let words = Words::new(transcripts);
    let voices = heard(project, &words);
    let track = project.subtitles().map(|(t, _)| t).filter(|_| !fresh);
    // Words put right on another timeline are right here too, but this
    // one's own go first.
    let others = || project.shorts.iter().flat_map(|s| &s.tracks).filter(|t| t.subtitles.is_some() && !fresh);
    let mut fixes: HashMap<Which, String> = others().flat_map(|t| corrections(Some(t), project, &words)).collect();
    fixes.extend(corrections(track, project, &words));
    // The first lines here leave out what the others do.
    let theirs: Vec<Stretch> = if track.is_none() { others().filter_map(|t| t.subtitles.as_ref()).flat_map(|s| s.skipped.clone()).collect() } else { Vec::new() };
    let skipped = project.subtitles().filter(|_| !fresh).map_or(&theirs[..], |(_, s)| &s.skipped);
    let skips = |h: &Heard| {
        let t = Time((h.from.0 + h.to.0) / 2);
        skipped.iter().any(|p| p.media == h.which.0 && p.from <= t && t < p.to)
    };

    // The lines that still say what is heard under them, and where in which
    // voice that is.
    let mut places: HashMap<Which, Vec<(usize, usize)>> = HashMap::new();
    for (v, voice) in voices.iter().enumerate() {
        for (i, h) in voice.iter().enumerate() {
            places.entry(h.which).or_default().push((v, i));
        }
    }
    struct Kept<'a> {
        clip: &'a Clip,
        said: Vec<(usize, usize)>,
    }
    let mut kept: Vec<Kept> = Vec::new();
    let mut out = Update { skip: theirs.clone(), ..Update::default() };
    for clip in track.into_iter().flat_map(|t| &t.clips) {
        let Some(spoken) = &clip.spoken else {
            // Written by hand: nothing to go by, so it stays.
            kept.push(Kept { clip, said: Vec::new() });
            continue;
        };
        let Some(of) = words.of(spoken, project) else {
            kept.push(Kept { clip, said: Vec::new() });
            continue;
        };
        let (from, to) = (clip.start.as_secs_f64() - slack, clip.end().as_secs_f64() + slack);
        let under = |&(v, i): &(usize, usize)| {
            let m = voices[v][i].middle();
            from <= m && m <= to
        };
        let near = |&(v, i): &(usize, usize)| {
            let m = voices[v][i].middle();
            (from - m).max(m - to).max(0.0)
        };
        let said: Vec<(usize, usize)> =
            of.iter().filter_map(|w| places.get(w)?.iter().min_by(|a, b| near(a).total_cmp(&near(b))).copied()).collect();
        let below = said.iter().filter(|p| under(p)).count();
        let fits = if spoken.timed { below * 2 >= said.len() } else { below == said.len() };
        if !of.is_empty() && said.len() == of.len() && fits {
            kept.push(Kept { clip, said });
        } else {
            out.remove.push(clip.id);
        }
    }
    // One with something new said in the middle of it doesn't, either.
    let mut covered: HashSet<(usize, usize)> = kept.iter().flat_map(|k| k.said.iter().copied()).collect();
    let mut broken: Vec<ClipId> = Vec::new();
    for k in &kept {
        let (Some(&(v, first)), Some(&(w, last))) = (k.said.first(), k.said.last()) else { continue };
        if v == w && first <= last && (first..=last).any(|i| !covered.contains(&(v, i)) && !skips(&voices[v][i])) {
            broken.push(k.clip.id);
        }
    }
    kept.retain(|k| !broken.contains(&k.clip.id));
    if !broken.is_empty() {
        covered = kept.iter().flat_map(|k| k.said.iter().copied()).collect();
        out.remove.extend(broken);
    }

    // When the lines that stay need the track: only while their words are
    // said, as they can end sooner, unless the user placed them.
    let needs = |k: &Kept| {
        let own = k.clip.spoken.as_ref().is_some_and(|s| !s.timed);
        let said = k.said.iter().map(|&(v, i)| voices[v][i].end).fold(f64::MIN, f64::max);
        let end = k.clip.end().as_secs_f64();
        (k.clip.start.as_secs_f64(), if own && !k.said.is_empty() { end.min(ceil(said, rate)) } else { end })
    };
    let mut taken: Vec<(f64, f64)> = kept.iter().map(needs).collect();

    let shape = Shape::of(&project.settings);
    for (v, voice) in voices.iter().enumerate() {
        let mut lines = Vec::new();
        for run in runs(voice, &|i| covered.contains(&(v, i)) || skips(&voice[i])) {
            let texts: Vec<&str> = voice[run.clone()].iter().map(|h| fixes.get(&h.which).map_or_else(|| words.text(h.which), String::as_str)).collect();
            for part in breaks(&voice[run.clone()], &texts, shape.row() * ROWS) {
                let said = &voice[run.start + part.start..run.start + part.end];
                let text = texts[part].iter().filter(|t| !t.is_empty()).copied().collect::<Vec<_>>().join(" ");
                if text.is_empty() {
                    out.skip.extend(parts(said));
                } else {
                    lines.push((said, text));
                }
            }
        }
        let mut here = Vec::new();
        for (said, text) in lines {
            let (mut start, mut end) = (floor(said[0].start, rate), ceil(said[said.len() - 1].end, rate));
            let whole = end - start;
            for &(a, b) in &taken {
                // Whichever side of it leaves more.
                if a < end && b > start {
                    if a - start >= end - b { end = a } else { start = b }
                }
            }
            // Said under others, or with no room left for it.
            if end - start < whole * 0.7 || end - start < slack / 2.0 {
                continue;
            }
            let below = said.iter().filter(|h| (start - slack..=end + slack).contains(&h.middle())).count();
            let spoken = Spoken {
                parts: parts(said),
                fixed: said.iter().any(|h| fixes.contains_key(&h.which)),
                timed: below < said.len(),
                words: said.iter().map(|h| SaidWord { media: h.which.0, at: h.from, text: words.text(h.which).into() }).collect(),
            };
            taken.push((start, end));
            here.push(NewLine { start, end, text: rows(&text, shape.row()), spoken: Some(spoken) });
        }
        out.add.extend(here);
    }
    out.add.sort_by(|a, b| a.start.total_cmp(&b.start));

    // They stay a little longer than their words, where there is room.
    let film = project.tracks.iter().filter(|t| t.subtitles.is_none()).map(Track::end).max().unwrap_or(Time::ZERO).as_secs_f64();
    taken.sort_by(|a, b| a.0.total_cmp(&b.0));
    for line in &mut out.add {
        let next = taken[taken.partition_point(|t| t.0 <= line.start)..].first().map_or(film, |t| t.0).max(line.end);
        let wanted = (line.end + LINGER).max(line.start + SHORTEST);
        line.end = if next - wanted < FLICKER { next } else { ceil(wanted, rate) };
    }
    for k in &kept {
        let (start, end) = (k.clip.start.as_secs_f64(), k.clip.end().as_secs_f64());
        if let Some(line) = out.add.iter().find(|l| l.start > start && l.start < end - 1e-6) {
            out.ends.push((k.clip.id, line.start));
        }
    }
    out
}

fn floor(secs: f64, rate: Rate) -> f64 {
    Time::from_frames((secs * rate.fps() + 1e-6).floor() as i64, rate).as_secs_f64()
}

fn ceil(secs: f64, rate: Rate) -> f64 {
    Time::from_frames((secs * rate.fps() - 1e-6).ceil() as i64, rate).as_secs_f64()
}

/// Words that go on from each other: up to one that is `left` out, or a
/// pause.
fn runs(voice: &[Heard], left: &dyn Fn(usize) -> bool) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    for i in (0..voice.len()).filter(|&i| !left(i)) {
        match out.last_mut() {
            Some(run) if run.end == i && voice[i].start - voice[i - 1].end < PAUSE => run.end = i + 1,
            _ => out.push(i..i + 1),
        }
    }
    out
}

/// How a word ends, as a place to break after: 0 is the best.
fn ending(text: &str) -> f64 {
    let bare = text.trim_end_matches(['"', '\'', '”', '’', ')', '»']);
    if bare.ends_with(['.', '?', '!', '…', '。', '？', '！']) {
        0.0
    } else if bare.ends_with([',', ';', ':', '—', '–', '，', '、']) {
        0.25
    } else if text.chars().count() <= 3 {
        // Mostly words that belong with the next one: "the", "of", "to".
        1.3
    } else {
        1.0
    }
}

/// Where to break words said in one go into lines of at most `most`
/// characters: after sentences, clauses and pauses rather than anywhere, and
/// into few lines that are neither very short nor very uneven.
fn breaks(said: &[Heard], texts: &[&str], most: usize) -> Vec<Range<usize>> {
    let n = said.len();
    let lengths: Vec<usize> = texts.iter().map(|t| t.chars().count()).collect();
    // The best way to break the words from each on, and where it breaks next.
    let mut best = vec![(f64::MAX, n); n + 1];
    best[n].0 = 0.0;
    for i in (0..n).rev() {
        let (mut chars, mut inside) = (0, 0.0);
        for j in i..n {
            chars += lengths[j] + usize::from(chars > 0 && lengths[j] > 0);
            let secs = said[j].end - said[i].start;
            // A single word is a line however long it is.
            if j > i && (chars > most || secs > LONGEST) {
                break;
            }
            let pause = said.get(j + 1).map_or(0.0, |next| next.start - said[j].end);
            let after = if j + 1 == n {
                0.0
            } else if pause >= 0.35 {
                ending(texts[j]).min(0.3)
            } else {
                ending(texts[j])
            };
            let empty = 1.0 - chars as f64 / most as f64;
            let short = 0.5 * (1.0 - secs / SHORTEST).max(0.0) + if chars < 10 { 0.3 } else { 0.0 };
            let cost = 0.3 + after + short + 0.2 * empty * empty + inside + best[j + 1].0;
            if cost < best[i].0 {
                best[i] = (cost, j + 1);
            }
            if ending(texts[j]) == 0.0 {
                inside += 0.7;
            }
            if pause >= 0.5 {
                inside += 0.6;
            }
        }
    }
    let mut out = Vec::new();
    let mut i = 0;
    while i < n {
        out.push(i..best[i].1);
        i = best[i].1;
    }
    out
}

/// `text` in rows of about `row` characters, as even as they can be.
pub(super) fn rows(text: &str, row: usize) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let one = words.join(" ");
    if one.chars().count() <= row || words.len() < 2 {
        return one;
    }
    let uneven = |i: usize| {
        let (a, b) = (words[..i].join(" "), words[i..].join(" "));
        let longest = a.chars().count().max(b.chars().count()) as f64;
        // A little less even, to break where the sentence does.
        longest + 6.0 * ending(words[i - 1])
    };
    let at = (1..words.len()).min_by(|&a, &b| uneven(a).total_cmp(&uneven(b))).unwrap_or(1);
    format!("{}\n{}", words[..at].join(" "), words[at..].join(" "))
}

/// The most characters in a row of `project`'s subtitles.
pub(super) fn row(project: &Project) -> usize {
    Shape::of(&project.settings).row()
}

/// The stretches of media `said` is, joined where they go on.
fn parts(said: &[Heard]) -> Vec<Stretch> {
    let mut out: Vec<Stretch> = Vec::new();
    let mut last: Option<Which> = None;
    for h in said {
        match out.last_mut() {
            // The next word, or one or two on, past what isn't speech.
            Some(p) if p.media == h.which.0 && last.is_some_and(|l| l.1 + 1 == h.which.1) => p.to = h.to.max(p.to),
            _ => out.push(Stretch { media: h.which.0, from: h.from, to: h.to }),
        }
        last = Some(h.which);
    }
    // One said in no time at all still has a middle to find it by.
    for p in &mut out {
        p.to = p.to.max(p.from + Time(2));
    }
    out
}

/// The words of the lines that don't have theirs yet, for those whose
/// transcript is there to say.
pub fn missing_words(project: &Project, transcripts: &Transcripts) -> Vec<(ClipId, Vec<SaidWord>)> {
    let words = Words::new(transcripts);
    let lines = project.subtitles().into_iter().flat_map(|(t, _)| &t.clips);
    lines
        .filter_map(|c| Some((c, c.spoken.as_ref().filter(|s| s.words.is_empty())?)))
        .filter_map(|(c, spoken)| {
            let found: Vec<SaidWord> = words
                .of(spoken, project)?
                .into_iter()
                .filter_map(|(media, i)| words.all.get(&media)?.get(i).map(|w| SaidWord { media, at: Time::from_secs_f64(w.start), text: w.text.clone() }))
                .collect();
            (!found.is_empty()).then_some((c.id, found))
        })
        .collect()
}

/// When a line is best split so that its first `count` words are in the first
/// half: in timeline seconds. None when the transcript can't say.
pub fn split_time(project: &Project, transcripts: &Transcripts, clip: &Clip, count: usize) -> Option<f64> {
    let words = Words::new(transcripts);
    let of = words.of(clip.spoken.as_ref()?, project)?;
    let said: Vec<&str> = of.iter().map(|&w| words.text(w)).collect();
    let now: Vec<&str> = clip.title.as_ref()?.text.split_whitespace().collect();
    // The word said that the last of them goes with.
    let mut left = count;
    let shared = line_up(&said, &now);
    let last = shared.iter().position(|w| {
        let here = w.split_whitespace().count();
        left = left.saturating_sub(here);
        left == 0
    })?;
    let voices = heard(project, &words);
    let (from, to) = (clip.start.as_secs_f64(), clip.end().as_secs_f64());
    let find = |w: Which| voices.iter().flatten().find(|h| h.which == w && (from..to).contains(&h.middle()));
    let (a, b) = (find(of[last])?, find(*of.get(last + 1)?)?);
    Some((a.end + b.start) / 2.0)
}

/// `project`'s subtitles as an `.srt` file, for the part of the timeline from
/// `from` to `to`. Empty when there are none there.
pub fn srt(project: &Project, from: Time, to: Time) -> String {
    let stamp = |t: Time| {
        let ms = (t.as_secs_f64() * 1000.0).round() as i64;
        format!("{:02}:{:02}:{:02},{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
    };
    let mut out = String::new();
    let mut n = 0;
    for clip in project.subtitles().into_iter().flat_map(|(t, _)| &t.clips) {
        let (start, end) = (clip.start.max(from), clip.end().min(to));
        let Some(title) = clip.title.as_ref().filter(|_| start < end) else { continue };
        // A blank row would end the line there.
        let text: Vec<&str> = title.text.lines().chain(title.detail.lines()).map(str::trim).filter(|l| !l.is_empty()).collect();
        if text.is_empty() {
            continue;
        }
        n += 1;
        out.push_str(&format!("{n}\n{} --> {}\n{}\n\n", stamp(start - from), stamp(end - from), text.join("\n")));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corrected_words_go_to_the_words_they_replace() {
        let up = |said: &str, now: &str| line_up(&said.split(' ').collect::<Vec<_>>(), &now.split(' ').collect::<Vec<_>>());
        assert_eq!(up("this is leaf log", "This is Leaflogue"), ["This", "is", "Leaflogue", ""]);
        assert_eq!(up("a big dog", "a very big dog"), ["a very", "big", "dog"]);
        assert_eq!(up("a big dog", "a dog"), ["a", "", "dog"]);
        assert_eq!(up("gonna go", "going to go"), ["going to", "go"]);
        assert_eq!(up("one two", "nothing alike here"), ["nothing alike", "here"]);
        assert_eq!(up("one two", "zero one two"), ["zero one", "two"]);
        assert_eq!(line_up(&["a", "b"], &[]), ["", ""]);
        assert!(line_up(&[], &["a"]).is_empty());
    }

    #[test]
    fn rows_are_even_and_break_where_the_sentence_does() {
        assert_eq!(rows("Short enough", 42), "Short enough");
        assert_eq!(rows("A year later I had four hundred lines, and I remembered the books.", 42), "A year later I had four hundred lines,\nand I remembered the books.");
        assert_eq!(rows("One\ntwo", 42), "One two");
    }
}
