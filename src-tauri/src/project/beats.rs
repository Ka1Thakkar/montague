//! Beats: the moments the parts of a card come on, such as each point of a
//! list as it is said. They are moments in the footage, as markers are, so
//! they follow the cut. One whose moment was cut, or isn't while its card is
//! on screen, is left for the card to space between the others.

use std::ops::Range;

use serde::{Deserialize, Serialize};

use super::card::{Card, Template};
use super::model::{Clip, MediaId, Project, Track};
use super::subtitles::{self, Heard, Transcripts, Words};
use super::time::Time;
use crate::align::{self, Take};
use crate::index::transcript::Word;

/// A moment in a media file, in its own time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Beat {
    pub media: MediaId,
    pub at: Time,
}

/// Said up to this long before its card starts, seconds, a part is there from
/// the start. A cut or a snap to a frame can be that far off.
const JUST_BEFORE: f64 = 0.3;

impl Card {
    /// What of it can each come on at a beat: the words of a text or a quote,
    /// and the points of a list. The others come on all together.
    pub fn parts(&self) -> Vec<&str> {
        match self.template {
            Template::Text | Template::Quote => self.text.split_whitespace().collect(),
            Template::List => self.text.lines().map(str::trim).filter(|l| !l.is_empty()).collect(),
            Template::Name | Template::Link | Template::Callout | Template::Photo => Vec::new(),
        }
    }

    /// Its beats for when it says what `now` does instead: the parts before
    /// and after what changed keep theirs.
    pub(super) fn beats_for(&self, now: &Card) -> Vec<Option<Beat>> {
        if self.beats.is_empty() {
            return Vec::new();
        }
        let (was, is) = (self.parts(), now.parts());
        if was.len() == is.len() {
            return self.beats.clone();
        }
        let beat = |i: usize| self.beats.get(i).copied().flatten();
        let most = was.len().min(is.len());
        let before = was.iter().zip(&is).take_while(|(a, b)| a == b).count();
        let after = was.iter().rev().zip(is.iter().rev()).take(most - before).take_while(|(a, b)| a == b).count();
        (0..is.len())
            .map(|i| if i < before { beat(i) } else if i >= is.len() - after { beat(i + was.len() - is.len()) } else { None })
            .collect()
    }
}

impl Project {
    /// When on the timeline the parts of `clip`'s card come on, in seconds
    /// from where the card starts: nothing for those that no longer have a
    /// moment. Never earlier than the part before.
    pub fn beat_times(&self, track: &Track, clip: &Clip) -> Vec<Option<f64>> {
        let Some(card) = clip.card.as_ref().filter(|c| !c.beats.is_empty()) else { return Vec::new() };
        let Some(run) = track.card_run(clip) else { return Vec::new() };
        let (start, end) = (track.clips[*run.start()].start, track.clips[*run.end()].end());
        let mut last = start - Time::from_secs_f64(JUST_BEFORE);
        let time = |beat: &Option<Beat>| {
            let beat = (*beat)?;
            last = self.moments(beat.media, beat.at).into_iter().find(|&t| t >= last && t < end)?;
            Some((last - start).max(Time::ZERO).as_secs_f64())
        };
        card.beats.iter().map(time).collect()
    }

    /// The moment in the footage at `t` seconds on the timeline: in what is
    /// heard then, or else in what is seen.
    pub fn beat_at(&self, t: f64) -> Option<Beat> {
        let t = Time::from_secs_f64(t);
        let there = |heard: bool| {
            let clips = self.tracks.iter().filter_map(|track| Some((track, track.clip_at(t)?)));
            clips.filter(|(track, c)| !c.is_drawn() && (!heard || subtitles::speaks(self, track, c))).find_map(|(_, c)| Some(Beat { media: c.media, at: c.source_at(t)? }))
        };
        there(true).or_else(|| there(false))
    }
}

/// Where the parts of a card are said.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Said {
    /// One for each part, or none at all when nothing of it is said.
    pub beats: Vec<Option<Beat>>,
    /// When the last of it has been said, timeline seconds.
    pub until: f64,
}

/// Looks for what `card` says in what is heard from `from` to `to`, timeline
/// seconds.
pub fn listen(project: &Project, transcripts: &Transcripts, card: &Card, from: f64, to: f64) -> Said {
    let parts = card.parts();
    let words: Vec<String> = parts.iter().flat_map(|p| p.split_whitespace()).map(String::from).collect();
    // A list's points are each said at some time; the rest is one saying.
    let mut lines: Vec<Range<usize>> = Vec::new();
    if card.template == Template::List {
        for p in &parts {
            let start = lines.last().map_or(0, |l| l.end);
            lines.push(start..start + p.split_whitespace().count());
        }
    } else if !words.is_empty() {
        lines.push(0..words.len());
    }
    let mut best = (0.0, Said::default());
    let said = Words::new(transcripts);
    for voice in subtitles::heard(project, &said) {
        let voice: Vec<Heard> = voice.into_iter().filter(|h| h.start >= from - JUST_BEFORE && h.start < to).collect();
        let heard: Vec<Word> = voice.iter().map(|h| Word { start: h.start, end: h.end, text: said.text(h.which).into(), p: 1.0 }).collect();
        let takes = align::align(&words, &lines, &[(0, &heard)]);
        let (score, chosen) = in_order(&takes);
        if score <= best.0 {
            continue;
        }
        let beat = |start: f64| voice.iter().find(|h| (h.start - start).abs() < 1e-3).map(|h| Beat { media: h.which.0, at: h.from });
        let beats = if card.template == Template::List {
            chosen.iter().map(|t| t.and_then(|t| beat(t.start))).collect()
        } else {
            chosen[0].map(|t| t.words.iter().map(|w| w.and_then(|(start, _)| beat(start))).collect()).unwrap_or_default()
        };
        let until = chosen.iter().flatten().map(|t| t.end).fold(from, f64::max);
        best = (score, Said { beats, until });
    }
    best.1
}

/// One take of each line, or none, so that they follow each other: as many
/// as can, and of those the best said.
fn in_order(lines: &[Vec<Take>]) -> (f64, Vec<Option<&Take>>) {
    // The best way to get to each take: how good, and by which one before.
    let mut ways: Vec<(f64, usize, &Take, Option<usize>)> = Vec::new();
    for (i, takes) in lines.iter().enumerate() {
        let known = ways.len();
        for t in takes {
            let before = (0..known).filter(|&w| ways[w].2.end <= t.start + 1e-6).max_by(|&a, &b| ways[a].0.total_cmp(&ways[b].0));
            ways.push((before.map_or(0.0, |w| ways[w].0) + 1.0 + t.quality, i, t, before));
        }
    }
    let mut chosen = vec![None; lines.len()];
    let mut at = (0..ways.len()).max_by(|&a, &b| ways[a].0.total_cmp(&ways[b].0));
    let score = at.map_or(0.0, |w| ways[w].0);
    while let Some(w) = at {
        chosen[ways[w].1] = Some(ways[w].2);
        at = ways[w].3;
    }
    (score, chosen)
}
