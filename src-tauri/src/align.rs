//! Lines up a script with what was said: for each sentence of the script,
//! every take of it in the footage, with when each word was said and how
//! clean the take is.
//!
//! People record a script a sentence or a paragraph at a time, stumbling,
//! restarting and doing lines again. So each sentence is matched on its own
//! against every transcript, and every place it was said is a take. A take
//! is found with a semi-global alignment of the sentence's words (all of
//! them) against a stretch of the transcript (any stretch): words that
//! match, or nearly match, score; skipped and extra words cost. The best
//! stretch is a take; it is then set aside and the search runs again for
//! the next one, until what is left is too poor to be the line at all.

use std::ops::Range;

use serde::Serialize;

use crate::index::transcript::{Word as Heard, normalise};

/// What a word scores when it matches exactly, nearly, or not at all.
const EXACT: f64 = 2.0;
const NEAR: f64 = 1.0;
const WRONG: f64 = -1.0;
/// A script word the take leaves out.
const SKIPPED: f64 = -1.5;
/// A word said in the take that isn't in the script: a filler, a restart,
/// an aside.
const EXTRA: f64 = -1.0;
/// At least this share of a sentence's words must be said for a stretch to
/// count as a take of it.
const MIN_COVERAGE: f64 = 0.6;
/// No more takes than this of one sentence in one file.
const MAX_TAKES: usize = 12;
/// A gap between two words longer than this is worth saying.
const LONG_PAUSE: f64 = 1.2;

/// The script's sentences, as ranges of its spoken words. A sentence ends
/// at a word ending in `.`, `!` or `?` (quotes and brackets after it
/// allowed), and at the end of a section.
pub fn sentences(words: &[crate::script::Word]) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0;
    for (i, w) in words.iter().enumerate() {
        let last_in_section = words.get(i + 1).is_none_or(|next| next.section != w.section);
        let ends = w.text.trim_end_matches(['"', '\'', ')', ']', '”', '’', '*', '_']).ends_with(['.', '!', '?', '…']);
        if ends || last_in_section {
            out.push(start..i + 1);
            start = i + 1;
        }
    }
    out
}

/// One place a sentence was said.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Take {
    pub media: u64,
    /// From the first matched word's start to the last one's end, in the
    /// media's own seconds.
    pub start: f64,
    pub end: f64,
    /// For each of the sentence's words, when it was said, if it was.
    #[serde(skip)]
    pub words: Vec<Option<(f64, f64)>>,
    /// The share of the sentence's words said.
    pub coverage: f64,
    /// Words said in the take that aren't in the script.
    pub extra: usize,
    /// The longest gap between two words, in seconds.
    pub longest_pause: f64,
    /// How sure transcription was of the matched words, 0 to 1.
    pub confidence: f64,
    /// 0 to 1: complete, clean, fluent takes score high.
    pub quality: f64,
    /// What's wrong with it, in words.
    pub flags: Vec<String>,
}

/// Every take of each sentence in each transcript, in sentence order; each
/// sentence's takes in the order they were said (by media, then time).
pub fn align(script: &[String], sentences: &[Range<usize>], media: &[(u64, &[Heard])]) -> Vec<Vec<Take>> {
    let script: Vec<String> = script.iter().map(|w| normalise(w)).collect();
    sentences
        .iter()
        .map(|range| {
            let wanted = &script[range.clone()];
            let mut takes: Vec<Take> = media.iter().flat_map(|(id, heard)| takes_in(*id, wanted, heard)).collect();
            takes.sort_by(|a, b| a.media.cmp(&b.media).then(a.start.total_cmp(&b.start)));
            takes
        })
        .collect()
}

/// The take to suggest: the best quality, or the later of two within a
/// whisker of each other, since people keep going until a line is right.
pub fn best(takes: &[Take]) -> Option<&Take> {
    let top = takes.iter().map(|t| t.quality).fold(f64::NEG_INFINITY, f64::max);
    takes.iter().rev().find(|t| t.quality >= top - 0.05)
}

/// What of a take to put in the cut, as stretches of the media's own
/// seconds: from just before its first word to just after its last, with
/// any pause longer than `pause` closed up to `pause`. Where a hold falls
/// (a media time and the seconds of silence to keep there, from a pacing
/// cue), up to that much silence stays instead. The room left either side
/// of a word stops at the words around it, so no fragment of a false start
/// or the next line slips in.
pub fn keep(take: &Take, heard: &[Heard], pause: f64, holds: &[(f64, f64)]) -> Vec<(f64, f64)> {
    const EPS: f64 = 1e-6;
    let half = pause.max(0.0) / 2.0;
    // The silence to keep between `a` and `b`, at least `pause`.
    let hold = |a: f64, b: f64| {
        holds.iter().filter(|(at, _)| *at >= a - EPS && *at <= b + EPS).map(|(_, s)| *s).fold(pause.max(0.0), f64::max)
    };
    let inside = |w: &Heard| w.start >= take.start - EPS && w.end <= take.end + EPS;
    let Some(first) = heard.iter().position(inside) else { return Vec::new() };
    let last = heard.iter().rposition(inside).unwrap_or(first);
    let before = first.checked_sub(1).map_or(0.0, |i| heard[i].end);
    let after = heard.get(last + 1).map_or(f64::INFINITY, |w| w.start);
    let words = &heard[first..=last];
    let (open, close) = (words[0].start, words[words.len() - 1].end);
    // A hold before the first word or after the last is all lead or tail.
    let lead = if holds.iter().any(|(at, _)| *at <= open + EPS) { hold(f64::NEG_INFINITY, open) } else { half };
    let tail = if holds.iter().any(|(at, _)| *at >= close - EPS) { hold(close, f64::INFINITY) } else { half };
    let mut out = Vec::new();
    let mut start = (open - lead).max(before).max(0.0);
    for pair in words.windows(2) {
        let keep = hold(pair[0].end, pair[1].start);
        if pair[1].start - pair[0].end > keep {
            out.push((start, pair[0].end + keep - half));
            start = pair[1].start - half;
        }
    }
    out.push((start, (close + tail).min(after)));
    out
}

/// How fast the script is spoken in its takes: words a minute over the
/// best take of each sentence said, pauses within a sentence included,
/// gaps between sentences not. None until there's enough to go on.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pace {
    pub wpm: f64,
    pub words: usize,
    pub seconds: f64,
    pub sentences: usize,
}

/// Fewer words than this, and a pace means little.
const PACE_MIN_WORDS: usize = 20;

pub fn pace(takes: &[Vec<Take>]) -> Option<Pace> {
    let (mut words, mut seconds, mut sentences) = (0, 0.0, 0);
    for take in takes.iter().filter_map(|t| best(t)) {
        let said = take.words.iter().filter(|w| w.is_some()).count();
        if said < 2 || take.end <= take.start {
            continue;
        }
        words += said;
        seconds += take.end - take.start;
        sentences += 1;
    }
    (words >= PACE_MIN_WORDS && seconds > 0.0).then_some(Pace {wpm: words as f64 / seconds * 60.0, words, seconds, sentences })
}

/// When in a take of the sentence `range` a cue falls, in the media's own
/// seconds: just after the word it follows (`after`), or for a cue that
/// opens a section, just before the word it precedes (`before`). Words the
/// take left out are passed over to the nearest said one. None when the cue
/// belongs to another sentence.
pub fn cue_time(take: &Take, range: &Range<usize>, after: Option<usize>, before: Option<usize>) -> Option<f64> {
    let said = |i: usize| take.words.get(i - range.start).copied().flatten();
    match (after, before) {
        (Some(a), _) if range.contains(&a) => Some((range.start..=a).rev().find_map(said).map_or(take.start, |w| w.1)),
        (None, Some(b)) if range.contains(&b) => Some((b..range.end).find_map(said).map_or(take.start, |w| w.0)),
        _ => None,
    }
}

/// The takes of one sentence (`wanted`, normalised) in one transcript.
fn takes_in(media: u64, wanted: &[String], heard: &[Heard]) -> Vec<Take> {
    let spoken: Vec<usize> = (0..wanted.len()).filter(|&i| !wanted[i].is_empty()).collect();
    if spoken.is_empty() {
        return Vec::new();
    }
    let mut tokens: Vec<Option<String>> = heard.iter().map(|w| Some(normalise(&w.text)).filter(|t| !t.is_empty())).collect();
    let mut takes = Vec::new();
    while takes.len() < MAX_TAKES {
        let Some(found) = best_match(wanted, &tokens) else { break };
        let matched = found.pairs.len();
        if (matched as f64) < (spoken.len() as f64 * MIN_COVERAGE).max(1.0) {
            break;
        }
        // Set the stretch aside, so the next search finds another take.
        for t in &mut tokens[found.heard.clone()] {
            *t = None;
        }
        takes.push(describe(media, wanted, heard, &found));
    }
    takes
}

/// The best stretch of `heard` for all of `wanted`.
struct Found {
    /// The stretch of heard words it spans.
    heard: Range<usize>,
    /// (script word, heard word) for each word matched.
    pairs: Vec<(usize, usize)>,
}

/// Semi-global alignment: every script word is placed (matched or skipped),
/// while the heard words before and after the stretch are free. Heard words
/// already taken (`None`) never match.
fn best_match(wanted: &[String], heard: &[Option<String>]) -> Option<Found> {
    let (n, m) = (wanted.len(), heard.len());
    if m == 0 {
        return None;
    }
    // score[i][j]: best for the first i script words ending at heard j.
    let mut score = vec![vec![0.0f64; m + 1]; n + 1];
    let mut step = vec![vec![0u8; m + 1]; n + 1]; // 1 diagonal, 2 skip script word, 3 extra heard word
    for i in 1..=n {
        score[i][0] = score[i - 1][0] + skip_cost(&wanted[i - 1]);
        step[i][0] = 2;
    }
    for i in 1..=n {
        for j in 1..=m {
            let pair = score[i - 1][j - 1] + similarity(&wanted[i - 1], heard[j - 1].as_deref());
            let skip = score[i - 1][j] + skip_cost(&wanted[i - 1]);
            // Extra words only cost once the take has begun.
            let extra = score[i][j - 1] + if heard[j - 1].is_some() { EXTRA } else { EXTRA * 4.0 };
            let (best, s) = if pair >= skip && pair >= extra { (pair, 1) } else if skip >= extra { (skip, 2) } else { (extra, 3) };
            score[i][j] = best;
            step[i][j] = s;
        }
    }
    let end = (1..=m).max_by(|&a, &b| score[n][a].total_cmp(&score[n][b]))?;
    // Walk back to where the take starts.
    let (mut i, mut j) = (n, end);
    let mut pairs = Vec::new();
    while i > 0 {
        match step[i][j] {
            1 => {
                if similarity(&wanted[i - 1], heard[j - 1].as_deref()) > 0.0 {
                    pairs.push((i - 1, j - 1));
                }
                i -= 1;
                j -= 1;
            }
            2 => i -= 1,
            _ => j -= 1,
        }
    }
    pairs.reverse();
    let first = pairs.first()?.1;
    let last = pairs.last()?.1;
    Some(Found { heard: first..last + 1, pairs })
}

fn skip_cost(word: &str) -> f64 {
    if word.is_empty() { 0.0 } else { SKIPPED }
}

/// How well a heard word stands for a script word.
fn similarity(want: &str, heard: Option<&str>) -> f64 {
    let Some(heard) = heard else { return WRONG * 4.0 };
    if want.is_empty() {
        return 0.0;
    }
    if want == heard {
        return EXACT;
    }
    let longest = want.chars().count().max(heard.chars().count());
    if longest >= 4 && 1.0 - edit_distance(want, heard) as f64 / longest as f64 >= 0.75 {
        NEAR
    } else {
        WRONG
    }
}

fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let next = (row[j + 1] + 1).min(row[j] + 1).min(diagonal + usize::from(ca != *cb));
            diagonal = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[b.len()]
}

fn describe(media: u64, wanted: &[String], heard: &[Heard], found: &Found) -> Take {
    let spoken = wanted.iter().filter(|w| !w.is_empty()).count();
    let mut words = vec![None; wanted.len()];
    for &(i, j) in &found.pairs {
        words[i] = Some((heard[j].start, heard[j].end));
    }
    let inside = &heard[found.heard.clone()];
    let matched: Vec<usize> = found.pairs.iter().map(|&(_, j)| j).collect();
    let extra_words: Vec<&str> = found
        .heard
        .clone()
        .filter(|j| !matched.contains(j))
        .map(|j| heard[j].text.trim())
        .filter(|t| !normalise(t).is_empty())
        .collect();
    let longest_pause = inside.windows(2).map(|w| (w[1].start - w[0].end).max(0.0)).fold(0.0, f64::max);
    let confidence = found.pairs.iter().map(|&(_, j)| f64::from(heard[j].p)).sum::<f64>() / found.pairs.len().max(1) as f64;
    let coverage = found.pairs.len() as f64 / spoken.max(1) as f64;

    let mut flags = Vec::new();
    let missing: Vec<&str> = wanted.iter().zip(&words).filter(|(w, t)| !w.is_empty() && t.is_none()).map(|(w, _)| w.as_str()).collect();
    if !missing.is_empty() {
        flags.push(format!("leaves out: {}", missing.join(" ")));
    }
    // A script word said again inside the take is a restart.
    let repeats = extra_words.iter().filter(|t| wanted.contains(&normalise(t))).count();
    if repeats > 0 {
        flags.push(format!("restarts: says {} again", plural(repeats, "word")));
    }
    let others = extra_words.len() - repeats;
    if others > 0 {
        let said: Vec<&str> = extra_words.iter().filter(|t| !wanted.contains(&normalise(t))).copied().collect();
        flags.push(format!("adds: {}", said.join(" ")));
    }
    if longest_pause > LONG_PAUSE {
        flags.push(format!("pauses {longest_pause:.1} s"));
    }
    if confidence < 0.6 {
        flags.push("hard to make out".into());
    }

    let fluency = spoken as f64 / (spoken + extra_words.len()) as f64;
    let pause = if longest_pause > LONG_PAUSE { (LONG_PAUSE / longest_pause).max(0.5) } else { 1.0 };
    let quality = (coverage.powi(2) * 0.6 + fluency * 0.25 + confidence * 0.15) * pause;

    Take {
        media,
        start: heard[found.heard.start].start,
        end: heard[found.heard.end - 1].end,
        words,
        coverage,
        extra: extra_words.len(),
        longest_pause,
        confidence,
        quality,
        flags,
    }
}

fn plural(n: usize, word: &str) -> String {
    if n == 1 { format!("1 {word}") } else { format!("{n} {word}s") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script::parse;

    /// Words said one after another, 0.3 s each with a 0.1 s gap; `|`
    /// stands for a two-second pause.
    fn said(text: &str) -> Vec<Heard> {
        let mut t = 0.0;
        let mut out = Vec::new();
        for token in text.split_whitespace() {
            if token == "|" {
                t += 2.0;
                continue;
            }
            out.push(Heard { start: t, end: t + 0.3, text: token.to_string(), p: 0.9 });
            t += 0.4;
        }
        out
    }

    fn run(script: &str, heard: &[Heard]) -> Vec<Vec<Take>> {
        let parsed = parse(script);
        let words: Vec<String> = parsed.words.iter().map(|w| w.text.clone()).collect();
        align(&words, &sentences(&parsed.words), &[(1, heard)])
    }

    #[test]
    fn sentences_end_at_stops_and_sections() {
        let parsed = parse("Hi, I'm Kavan. This is \"the app.\" Really?\n\n## Next\nNo stop here\n\n## Last\nDone!");
        let s = sentences(&parsed.words);
        let text = |r: &Range<usize>| parsed.words[r.clone()].iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
        assert_eq!(s.iter().map(text).collect::<Vec<_>>(), ["Hi, I'm Kavan.", "This is \"the app.\"", "Really?", "No stop here", "Done!"]);
    }

    #[test]
    fn every_take_of_a_line_is_found_in_order() {
        let heard = said("hi i'm kavan | hi i'm kevin | hi I'm Kavan. this is the app");
        let takes = run("Hi, I'm Kavan. This is the app.", &heard);
        assert_eq!(takes.len(), 2);
        assert_eq!(takes[0].len(), 3, "three goes at the first line: {:?}", takes[0]);
        assert!(takes[0].windows(2).all(|w| w[0].start < w[1].start));
        // "kevin" isn't "kavan": the middle take leaves a word out.
        assert!(takes[0][1].coverage < 1.0);
        assert!(takes[0][1].flags.iter().any(|f| f.starts_with("leaves out: kavan")), "{:?}", takes[0][1].flags);
        assert!(takes[0][1].quality < takes[0][2].quality);
        assert_eq!(takes[1].len(), 1);
        assert_eq!(takes[1][0].coverage, 1.0);
    }

    #[test]
    fn a_take_knows_when_each_word_was_said() {
        let heard = said("um so this is the app");
        let takes = run("This is the app.", &heard);
        let take = &takes[0][0];
        let at = |i: usize| Some((heard[i].start, heard[i].end));
        assert_eq!(take.words, vec![at(2), at(3), at(4), at(5)]);
        // The filler before the line isn't part of the take.
        assert_eq!((take.start, take.end), (heard[2].start, heard[5].end));
        assert_eq!(take.extra, 0);
    }

    #[test]
    fn restarts_asides_and_pauses_are_flagged() {
        // A false start before the line is left out of the take, which
        // begins where the line does; a stumble inside it is flagged.
        let heard = said("i always used to i always used to carry | a book a book around honestly");
        let takes = run("I always used to carry a book around.", &heard);
        assert_eq!(takes[0].len(), 1, "{:?}", takes[0]);
        let take = &takes[0][0];
        assert_eq!(take.start, heard[4].start);
        assert_eq!(take.coverage, 1.0);
        assert!(take.flags.iter().any(|f| f == "restarts: says 2 words again"), "{:?}", take.flags);
        assert!(take.flags.iter().any(|f| f.starts_with("pauses 2.")), "{:?}", take.flags);
        // The aside after the last word isn't part of the take.
        assert!(!take.flags.iter().any(|f| f.contains("honestly")));
        let clean = &run("I always used to carry a book around.", &said("i always used to carry a book around"))[0][0];
        assert!(clean.quality > take.quality);
        assert!(clean.flags.is_empty());
    }

    #[test]
    fn near_spellings_still_match() {
        let takes = run("The colour grading looks great.", &said("the color grading looks great"));
        assert_eq!(takes[0][0].coverage, 1.0);
    }

    #[test]
    fn unsaid_lines_have_no_takes() {
        let takes = run("Hi, I'm Kavan. Nothing like this was recorded at all.", &said("hi i'm kavan"));
        assert_eq!(takes[0].len(), 1);
        assert!(takes[1].is_empty(), "{:?}", takes[1]);
    }

    #[test]
    fn takes_come_from_every_file() {
        let parsed = parse("Open it and you land on your library.");
        let words: Vec<String> = parsed.words.iter().map(|w| w.text.clone()).collect();
        let a = said("open it and you land on your library");
        let b = said("okay | open it and you land on your library");
        let takes = align(&words, &sentences(&parsed.words), &[(7, &b), (3, &a)]);
        assert_eq!(takes[0].iter().map(|t| t.media).collect::<Vec<_>>(), [3, 7]);
    }

    #[test]
    fn a_take_is_kept_with_a_little_room_and_its_long_pauses_closed() {
        // "Open it" twice: a false start, then the take; a long pause inside.
        let heard = said("Open it | Open it and | you land here. Next");
        let takes = run("Open it and you land here.", &heard);
        let take = best(&takes[0]).unwrap();
        let kept = keep(take, &heard, 0.4, &[]);
        assert_eq!(kept.len(), 2, "{kept:?}");
        // Starts 0.2 s before "Open" of the second go, which follows the
        // false start's "it" by more than that.
        let open = heard[2].start;
        assert!((kept[0].0 - (open - 0.2)).abs() < 1e-9);
        // The pause after "and" closes up: 0.2 s after it, 0.2 s before "you".
        assert!((kept[0].1 - (heard[4].end + 0.2)).abs() < 1e-9);
        assert!((kept[1].0 - (heard[5].start - 0.2)).abs() < 1e-9);
        // The room after "here." stops where "Next" begins.
        assert!((kept[1].1 - heard[8].start).abs() < 1e-9, "{kept:?}");
    }

    #[test]
    fn a_cue_falls_after_its_word_as_said() {
        let script = "_{title}_ Hi, I'm Kavan. _{wave}_ This is the app.";
        let parsed = parse(script);
        let heard = said("Hi, I'm Kavan. This is app.");
        let takes = run(script, &heard);
        let s = sentences(&parsed.words);
        let (title, wave) = (&parsed.cues[0], &parsed.cues[1]);
        let first = &takes[0][0];
        // Opening the section: just before "Hi,".
        assert_eq!(cue_time(first, &s[0], title.after_word, title.before_word), Some(heard[0].start));
        // After "Kavan.", in the first sentence, not the second.
        assert_eq!(cue_time(first, &s[0], wave.after_word, wave.before_word), Some(heard[2].end));
        assert_eq!(cue_time(&takes[1][0], &s[1], wave.after_word, wave.before_word), None);
    }

    #[test]
    fn a_cue_after_a_word_left_out_falls_after_the_last_one_said() {
        let script = "Open it and you land _{library}_ here.";
        let parsed = parse(script);
        let heard = said("Open it and you here.");
        let takes = run(script, &heard);
        let s = sentences(&parsed.words);
        let cue = &parsed.cues[0];
        // "land" wasn't said: after "you".
        assert_eq!(cue_time(&takes[0][0], &s[0], cue.after_word, cue.before_word), Some(heard[3].end));
    }

    #[test]
    fn a_pacing_hold_keeps_its_silence() {
        let heard = said("Open it and | you land here. Next");
        let takes = run("Open it and you land here.", &heard);
        let take = best(&takes[0]).unwrap();
        // A beat after "and": 1.5 s of the 2 s pause stays, ending 0.2 s
        // before "you" as any pause does.
        let kept = keep(take, &heard, 0.4, &[(heard[2].end, 1.5)]);
        assert_eq!(kept.len(), 2, "{kept:?}");
        assert!((kept[0].1 - (heard[2].end + 1.3)).abs() < 1e-9, "{kept:?}");
        assert!((kept[1].0 - (heard[3].start - 0.2)).abs() < 1e-9, "{kept:?}");
        // A hold longer than the pause keeps the whole pause: one stretch.
        assert_eq!(keep(take, &heard, 0.4, &[(heard[2].end, 3.0)]).len(), 1);
        // A beat after the last word keeps up to the next word.
        let end = keep(take, &heard, 0.4, &[(heard[5].end, 1.0)]);
        assert!((end[end.len() - 1].1 - heard[6].start).abs() < 1e-9, "{end:?}");
    }

    #[test]
    fn the_pace_comes_from_the_best_take_of_each_line() {
        // Words every 0.4 s: 150 words a minute, whatever the pauses
        // between lines. The stumbled first go doesn't count.
        let script = "One two three four five six seven. Eight nine ten eleven twelve thirteen fourteen. Fifteen sixteen seventeen eighteen nineteen twenty twentyone.";
        let heard = said("One two | One two three four five six seven. | Eight nine ten eleven twelve thirteen fourteen. | Fifteen sixteen seventeen eighteen nineteen twenty twentyone.");
        let p = pace(&run(script, &heard)).expect("enough words");
        assert_eq!((p.words, p.sentences), (21, 3));
        // Each line runs from its first word's start to its last's end:
        // 6 gaps of 0.4 s and a 0.3 s word.
        assert!((p.seconds - 3.0 * 2.7).abs() < 1e-9, "{p:?}");
        assert!((p.wpm - 21.0 / 8.1 * 60.0).abs() < 1e-9);
        assert_eq!(pace(&run("Too few words.", &said("Too few words."))), None);
    }
}
