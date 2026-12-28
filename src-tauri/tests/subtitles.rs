//! Subtitles made from transcripts, and kept in line with the cut.

use std::sync::Arc;

use montague_lib::index::transcript::{Segment, Transcript, Word};
use montague_lib::project::changeset::Intent;
use montague_lib::project::edit::Edge;
use montague_lib::project::session::{Edit, PlacementChange, Probe, Session};
use montague_lib::project::subtitles::{NewLine, Transcripts, missing_words, split_time, srt, update};
use montague_lib::project::{Clip, ClipId, MediaId, Project, Time, TitleChange, TrackKind};

const SAID: &str = "I read a lot, and I forget almost all of it. So I started writing one line for every chapter. | Just one. No highlights, no system. | A year later I had four hundred lines, and I remembered the books. | That is what leaf log does. | You finish a chapter, it asks you one question. And your answer is the note.";

/// `text` said at a word every 0.3 s from 0.5 s on, with a second's pause at
/// each "|".
fn transcript(text: &str) -> Arc<Transcript> {
    let mut t = 0.5;
    let mut segments = Vec::new();
    for part in text.split('|') {
        let words: Vec<Word> = part
            .split_whitespace()
            .map(|w| {
                let word = Word { start: t, end: t + 0.25, text: w.into(), p: 1.0 };
                t += 0.3;
                word
            })
            .collect();
        segments.push(Segment { start: words[0].start, end: words[words.len() - 1].end, text: part.trim().into(), words });
        t += 1.0;
    }
    Arc::new(Transcript { language: "en".into(), model: "test".into(), segments })
}

fn probe(name: &str, secs: f64, video: bool) -> Probe {
    Probe {
        path: format!("/media/{name}").into(),
        duration: Time::from_secs_f64(secs),
        has_video: video,
        has_audio: true,
        width: if video { 1920 } else { 0 },
        height: if video { 1080 } else { 0 },
        fps: 25.0,
        still: false,
        aspect: 16.0 / 9.0,
    }
}

struct Film {
    session: Session,
    transcripts: Transcripts,
    media: MediaId,
}

fn film() -> Film {
    let mut session = Session::default();
    session.import(&[probe("talk.mp4", 40.0, true)]).unwrap();
    let media = *session.project().media.keys().next().unwrap();
    Film { session, transcripts: Transcripts::from([(media, transcript(SAID))]), media }
}

impl Film {
    fn project(&self) -> &Project {
        self.session.project()
    }

    fn lines(&self) -> Vec<Clip> {
        self.project().subtitles().map(|(t, _)| t.clips.clone()).unwrap_or_default()
    }

    fn texts(&self) -> Vec<String> {
        self.lines().iter().map(|c| c.title.as_ref().unwrap().text.replace('\n', " ")).collect()
    }

    /// Brings them up to date; how many lines went, and came.
    fn update(&mut self, fresh: bool) -> (usize, usize) {
        let u = update(self.project(), &self.transcripts, fresh);
        let counts = (u.remove.len(), u.add.len());
        if !u.is_empty() {
            self.edit(u.edit(fresh));
        }
        self.project().validate().unwrap();
        counts
    }

    fn edit(&mut self, edit: Edit) {
        self.session.edit(&edit).unwrap_or_else(|e| panic!("{edit:?}: {e}"));
    }

    fn cut(&mut self, from: f64, to: f64) {
        let id = self.session.open_changeset("Cut", "test");
        self.session.propose(id, "Cut", Intent::CutSource { media: self.media, ranges: vec![(from, to)] }).unwrap();
        self.session.apply_changeset(id, None).unwrap();
    }

    fn say(&mut self, i: usize, text: &str) {
        let clips = vec![self.lines()[i].id];
        self.edit(Edit::SetTitle { clips, change: Box::new(TitleChange { text: Some(text.into()), ..Default::default() }) });
    }

    fn footage(&self) -> Vec<Clip> {
        self.project().tracks.iter().find(|t| t.name == "V1").unwrap().clips.clone()
    }

    /// When `word`, the first like it, is said in the media.
    fn when(&self, word: &str) -> (f64, f64) {
        let w = self.transcripts[&self.media].words().find(|w| w.text == word).unwrap().clone();
        (w.start, w.end)
    }
}

#[test]
fn a_transcript_becomes_lines_at_its_sentences() {
    let mut f = film();
    assert_eq!(f.update(false), (0, 7));
    assert_eq!(
        f.texts(),
        [
            "I read a lot, and I forget almost all of it.",
            "So I started writing one line for every chapter.",
            "Just one. No highlights, no system.",
            "A year later I had four hundred lines, and I remembered the books.",
            "That is what leaf log does.",
            "You finish a chapter, it asks you one question.",
            "And your answer is the note.",
        ]
    );
    let (track, look) = f.project().subtitles().unwrap();
    assert_eq!((track.name.as_str(), track.kind), ("Subtitles", TrackKind::Video));
    assert_eq!(f.project().tracks[0].id, track.id, "over everything");
    for c in f.lines() {
        assert!((0.99..=7.5).contains(&c.duration.as_secs_f64()), "{c:?}");
        let title = c.title.as_ref().unwrap();
        assert!(title.text.lines().count() <= 2 && title.text.lines().all(|l| l.chars().count() <= 42), "{:?}", title.text);
        assert_eq!((title.size, c.placement), (look.title.size, look.placement));
    }
    assert!((f.lines()[0].start.as_secs_f64() - 0.48).abs() < 1e-6, "on the frame it starts in");
    assert_eq!(f.update(false), (0, 0), "nothing left to do");
    // Adding to the film doesn't disturb them: the next track is under them.
    f.session.edit(&Edit::AddTrack { track: TrackKind::Video }).unwrap();
    assert!(f.project().tracks[0].subtitles.is_some());
    assert_eq!(f.project().tracks[1].name, "V2");
    // One step back takes it all away.
    f.session.undo();
    f.session.undo();
    assert!(f.project().subtitles().is_none());
}

#[test]
fn a_tall_picture_gets_shorter_lines() {
    let mut f = film();
    let rate = f.project().settings.rate;
    f.edit(Edit::SetFormat { width: 1080, height: 1920, rate });
    f.update(false);
    assert!(f.lines().len() > 8);
    for text in f.lines().iter().map(|c| c.title.clone().unwrap().text) {
        assert!(text.chars().count() <= 40, "{text:?}");
    }
    assert_eq!(f.update(false), (0, 0));
}

#[test]
fn cuts_change_only_the_lines_they_touch() {
    let mut f = film();
    f.update(false);
    f.say(4, "That is what Leaflogue does.");
    let before = f.lines();

    // Between lines, nothing needs to change.
    let end = f.when("system.").1;
    f.cut(end + 0.4, end + 0.9);
    assert_eq!(f.lines().len(), before.len());
    assert_eq!(f.update(false), (0, 0));

    // Out of the middle of one: still one line until it's updated.
    let (from, to) = (f.when("four").0 - 0.02, f.when("hundred").1 + 0.02);
    f.cut(from, to);
    assert_eq!(f.lines().len(), before.len(), "not split in two");
    assert_eq!(f.update(false), (1, 1));
    let texts = f.texts();
    assert_eq!(texts[3], "A year later I had lines, and I remembered the books.");
    assert_eq!(texts[4], "That is what Leaflogue does.");
    let same: Vec<ClipId> = f.lines().iter().map(|c| c.id).collect();
    assert_eq!(same.iter().filter(|id| before.iter().any(|c| c.id == **id)).count(), 6);

    // Bringing it back brings its words back.
    f.edit(Edit::Restore { media: f.media, from, to, at: None });
    assert_eq!(f.update(false), (1, 1));
    assert_eq!(f.texts()[3], "A year later I had four hundred lines, and I remembered the books.");
    assert_eq!(f.update(false), (0, 0));
}

#[test]
fn corrected_words_outlast_an_update() {
    let mut f = film();
    f.update(false);
    f.say(4, "That is what Leaflogue does!");
    // Its own line is cut into, away from the correction.
    let (from, to) = (f.when("That").0 - 0.02, f.when("That").1 + 0.02);
    f.cut(from, to);
    assert_eq!(f.update(false), (1, 1));
    assert_eq!(f.texts()[4], "is what Leaflogue does!");
    // And again.
    let (from, to) = (f.when("what").0 - 0.02, f.when("what").1 + 0.02);
    f.cut(from, to);
    f.update(false);
    assert_eq!(f.texts()[4], "is Leaflogue does!");
    // Starting again goes back to the transcript.
    f.update(true);
    assert_eq!(f.texts()[4], "is leaf log does.");
}

#[test]
fn a_deleted_line_stays_away_until_starting_again() {
    let mut f = film();
    f.update(false);
    let gone = f.lines()[2].id;
    f.edit(Edit::Delete { clips: vec![gone], ripple: false });
    assert_eq!(f.update(false), (0, 0));
    assert_eq!(f.lines().len(), 6);
    f.session.undo();
    assert_eq!(f.lines().len(), 7);
    assert_eq!(f.project().subtitles().unwrap().1.skipped, []);
    f.session.redo();
    f.update(true);
    assert_eq!(f.lines().len(), 7);
}

#[test]
fn only_what_is_heard_gets_lines() {
    let mut f = film();
    f.update(false);
    let track = f.project().tracks.iter().find(|t| t.name == "V1").unwrap().id;
    let mute = |on| Edit::SetTrack { track, name: None, muted: Some(on), hidden: None, locked: None, duck: None };
    f.edit(mute(true));
    assert_eq!(f.update(false), (7, 0));
    f.edit(mute(false));
    assert_eq!(f.update(false), (0, 7));
    // Backwards isn't speech.
    let clip = f.footage()[0].id;
    f.edit(Edit::SetSpeed { clips: vec![clip], speed: None, reverse: Some(true), ripple: true });
    assert_eq!(f.update(false), (7, 0));
    f.edit(Edit::SetSpeed { clips: vec![clip], speed: Some(2.0), reverse: Some(false), ripple: true });
    f.update(false);
    let first = &f.lines()[0];
    assert!((first.start.as_secs_f64() - 0.24).abs() < 0.05, "twice as soon");
    assert_eq!(f.update(false), (0, 0));
}

#[test]
fn music_with_words_gives_way_to_the_talk() {
    let mut f = film();
    f.session.import(&[probe("song.wav", 40.0, false)]).unwrap();
    let song = *f.project().media.keys().find(|id| **id != f.media).unwrap();
    f.transcripts.insert(song, transcript("la la la la la la la la la la la la"));
    f.update(false);
    assert_eq!(f.lines().len(), 7);
    assert!(f.texts().iter().all(|t| !t.contains("la la")));
    assert_eq!(f.update(false), (0, 0));
}

#[test]
fn sounds_that_are_not_speech_are_left_out() {
    let mut f = film();
    f.transcripts.insert(f.media, transcript("[Music playing] | Hello there everyone. | (laughs) | ♪ ♪"));
    f.update(false);
    assert_eq!(f.texts(), ["Hello there everyone."]);
}

#[test]
fn splitting_and_joining_keep_the_speech_with_the_words() {
    let mut f = film();
    f.update(false);
    let line = f.lines()[3].clone();
    let at = split_time(f.project(), &f.transcripts, &line, 8).unwrap();
    assert!((at - (f.when("lines,").1 + 0.025)).abs() < 0.001, "between the words, {at}");
    f.edit(Edit::SplitSubtitle { clip: line.id, words: 8, at: Some(at) });
    assert_eq!(f.texts()[3..5], ["A year later I had four hundred lines,", "and I remembered the books."]);
    assert_eq!(f.update(false), (0, 0), "both still say what is heard");

    let pair: Vec<ClipId> = f.lines()[3..5].iter().map(|c| c.id).collect();
    f.edit(Edit::JoinSubtitles { clips: pair });
    let joined = f.lines()[3].clone();
    assert_eq!((joined.title.clone(), joined.start, joined.duration), (line.title, line.start, line.duration));
    assert_eq!(f.update(false), (0, 0));
    let apart = vec![f.lines()[0].id, f.lines()[2].id];
    assert!(f.session.edit(&Edit::JoinSubtitles { clips: apart }).is_err());
    assert!(f.session.edit(&Edit::SplitSubtitle { clip: joined.id, words: 13, at: None }).is_err(), "nothing after the last word");

    // The blade splits its words too, and only when it is chosen.
    let middle = (joined.start.as_secs_f64() + joined.end().as_secs_f64()) / 2.0;
    f.edit(Edit::Split { at: middle, clips: vec![] });
    assert_eq!((f.lines().len(), f.footage().len()), (7, 2));
    assert_eq!(f.update(false), (0, 0), "a cut that takes nothing out changes nothing");
    f.edit(Edit::Split { at: middle, clips: vec![joined.id] });
    let halves = f.texts()[3..5].join(" ");
    assert_eq!(halves, "A year later I had four hundred lines, and I remembered the books.");
}

impl Film {
    /// The words of line `i` and when each is said, timeline seconds.
    fn said(&self, i: usize) -> Vec<(f64, String)> {
        let line = &self.lines()[i];
        let text = &line.title.as_ref().unwrap().text;
        self.project().words_said(line).into_iter().map(|(at, part)| ((at.as_secs_f64() * 1000.0).round() / 1000.0, text[part].to_string())).collect()
    }
}

fn words(said: &[(f64, &str)]) -> Vec<(f64, String)> {
    said.iter().map(|&(t, w)| (t, w.to_string())).collect()
}

#[test]
fn a_line_knows_when_its_words_are_said_whatever_is_cut_or_put_right() {
    let mut f = film();
    f.update(false);
    // From the start of the transcript: a word every 0.3 s from 0.5 s on.
    let first = f.said(0);
    assert_eq!(first[..4], words(&[(0.5, "I"), (0.8, "read"), (1.1, "a"), (1.4, "lot,")]));
    assert_eq!(first.len(), 11);

    // Sound cut out before a line moves it and its words alike.
    let before = f.said(4);
    f.cut(f.when("Just").0 - 0.2, f.when("system.").1 + 0.2);
    f.update(false);
    let after = f.said(3);
    assert_eq!(after.iter().map(|w| &w.1).collect::<Vec<_>>(), before.iter().map(|w| &w.1).collect::<Vec<_>>());
    let moved = before[0].0 - after[0].0;
    assert!(moved > 2.0 && before.iter().zip(&after).all(|(b, a)| (b.0 - a.0 - moved).abs() < 0.002), "{before:?} {after:?}");

    // Words put right are said when those they replace were.
    assert_eq!(f.said(3).iter().map(|w| w.1.as_str()).collect::<Vec<_>>(), ["That", "is", "what", "leaf", "log", "does."]);
    let was = f.said(3);
    f.say(3, "That is what\nLeaflogue really does.");
    let now = f.said(3);
    assert_eq!(now.iter().map(|w| w.1.as_str()).collect::<Vec<_>>(), ["That", "is", "what", "Leaflogue", "really", "does."]);
    assert_eq!((now[3].0, now[5].0), (was[3].0, was[5].0));
    f.say(3, "");
    assert!(f.said(3).is_empty());
}

#[test]
fn words_keep_their_times_through_speeds_splits_and_joins() {
    let mut f = film();
    f.update(false);
    let whole = f.said(3);
    let line = f.lines()[3].clone();
    let at = split_time(f.project(), &f.transcripts, &line, 8);
    f.edit(Edit::SplitSubtitle { clip: line.id, words: 8, at });
    assert_eq!((f.said(3), f.said(4)), (whole[..8].to_vec(), whole[8..].to_vec()));
    let pair = f.lines()[3..5].iter().map(|c| c.id).collect();
    f.edit(Edit::JoinSubtitles { clips: pair });
    assert_eq!(f.said(3), whole);

    // At twice the speed everything comes in half the time.
    let mut fast = film();
    let clips = vec![fast.footage()[0].id];
    fast.edit(Edit::SetSpeed { clips, speed: Some(2.0), reverse: None, ripple: true });
    fast.update(false);
    let all = |f: &Film| (0..f.lines().len()).flat_map(|i| f.said(i)).collect::<Vec<_>>();
    let (slow, quick) = (all(&f), all(&fast));
    assert_eq!(slow.len(), quick.len());
    assert!(slow.iter().zip(&quick).all(|(a, b)| a.1 == b.1 && (a.0 / 2.0 - b.0).abs() < 0.002), "{quick:?}");
}

#[test]
fn words_are_coloured_when_asked_and_from_the_start_in_a_tall_picture() {
    let mut f = film();
    f.update(false);
    let coloured = |f: &Film| f.project().subtitles().unwrap().1.colour_words;
    assert!(!coloured(&f), "not in a wide one");
    assert!(missing_words(f.project(), &f.transcripts).is_empty(), "each line has its words");

    // Lines from before their words were kept get them as it is switched on.
    let mut old = serde_json::to_value(f.project()).unwrap();
    let clips = old["tracks"][0]["clips"].as_array_mut().unwrap();
    for c in clips {
        assert!(c["spoken"].as_object_mut().unwrap().remove("words").is_some());
    }
    let before = f.lines();
    f.session = Session::recovered(serde_json::from_value(old).unwrap(), None);
    assert!(f.said(0).is_empty());
    let found = missing_words(f.project(), &f.transcripts);
    assert_eq!(found.len(), 7);
    f.edit(Edit::ColourWords { on: true, words: found });
    assert!(coloured(&f));
    assert_eq!(f.lines(), before);
    assert_eq!(f.update(false), (0, 0));
    assert!(f.session.edit(&Edit::ColourWords { on: true, words: vec![] }).is_err(), "it is on already");
    f.session.undo().unwrap();
    assert!(!coloured(&f) && f.said(0).is_empty(), "one step");

    let mut tall = film();
    let rate = tall.project().settings.rate;
    tall.edit(Edit::SetFormat { width: 1080, height: 1920, rate });
    tall.update(false);
    assert!(coloured(&tall));
    tall.edit(Edit::ColourWords { on: false, words: vec![] });
    assert!(!coloured(&tall));
}

#[test]
fn one_look_for_every_line() {
    let mut f = film();
    f.update(false);
    let one = f.lines()[2].id;
    let look = TitleChange { size: Some(0.08), text: Some("Just the one.".into()), ..Default::default() };
    f.edit(Edit::SetTitle { clips: vec![one], change: Box::new(look) });
    f.edit(Edit::Place { clips: vec![one], change: PlacementChange { y: Some(-0.3), ..Default::default() }, reset: false, at: None });
    assert!(f.lines().iter().all(|c| c.title.as_ref().unwrap().size == 0.08 && c.placement.y == -0.3));
    assert_eq!(f.texts()[2], "Just the one.");
    assert_eq!(f.texts()[6], "And your answer is the note.", "words are each line's own");
    // New lines look the same.
    f.cut(f.when("finish").0 - 0.02, f.when("finish").1 + 0.02);
    f.update(false);
    assert!(f.lines().iter().all(|c| c.title.as_ref().unwrap().size == 0.08 && c.placement.y == -0.3));
    f.edit(Edit::Place { clips: vec![one], change: Default::default(), reset: true, at: None });
    assert!(f.lines().iter().all(|c| c.placement.y == 0.39));
}

#[test]
fn lines_the_user_timed_are_left_where_they_are() {
    let mut f = film();
    f.update(false);
    let line = f.lines()[5].clone();
    let to = line.start.as_secs_f64() + 0.6;
    f.edit(Edit::Trim { clip: line.id, edge: Edge::Start, to });
    assert_eq!(f.update(false), (0, 0));
    assert!((f.lines()[5].start.as_secs_f64() - to).abs() < 0.021);
    // Moved right off its speech, it goes with the next update.
    let clip = f.lines()[6].id;
    f.edit(Edit::Move { clips: vec![clip], by: 8.0, track: None });
    assert_eq!(f.update(false), (1, 1));
}

#[test]
fn only_titles_go_on_their_track() {
    let mut f = film();
    f.update(false);
    let track = f.project().subtitles().unwrap().0.id;
    let clip = f.footage()[0].id;
    let e = f.session.edit(&Edit::Move { clips: vec![clip], by: 60.0, track: Some(track) }).unwrap_err();
    assert_eq!(e.to_string(), "only subtitles go on the subtitles track");
    // Added over the picture, a file goes under them.
    f.edit(Edit::Overlay { media: f.media, at: 1.0, from: None, length: Some(2.0) });
    assert!(f.project().tracks[0].subtitles.is_some());
    assert_eq!(f.project().tracks[1].clips.len(), 1);
    // The track can go, and V1 can't.
    let v1 = f.project().tracks.iter().find(|t| t.name == "V1").unwrap().id;
    let v2 = f.project().tracks[1].id;
    f.edit(Edit::RemoveTrack { track: v2 });
    assert!(f.session.edit(&Edit::RemoveTrack { track: v1 }).is_err());
    f.edit(Edit::RemoveTrack { track });
    assert!(f.project().subtitles().is_none());
}

#[test]
fn a_line_that_goes_on_across_a_cut_is_one_line() {
    let mut f = film();
    f.cut(f.when("later").1 + 0.01, f.when("I").0.max(f.when("later").1 + 0.04));
    f.update(false);
    assert_eq!(f.lines().len(), 7);
    // Written by hand, a line stays and others keep clear of it.
    let hand = NewLine { start: 0.0, end: 0.4, text: "[Rain]".into(), spoken: None };
    f.edit(Edit::Subtitles { add: vec![hand], remove: vec![], ends: vec![], skip: vec![], fresh: false });
    assert_eq!(f.texts()[0], "[Rain]");
    assert_eq!(f.update(false), (0, 0));
}

#[test]
fn an_srt_file_has_the_lines_and_their_times() {
    let mut f = film();
    f.update(false);
    let all = srt(f.project(), Time::ZERO, f.project().duration());
    assert!(all.starts_with("1\n00:00:00,480 --> 00:00:03,"), "{all}");
    assert!(all.contains("\n\n4\n"), "{all}");
    assert!(all.contains("A year later I had four hundred lines,\nand I remembered the books.\n"), "{all}");
    // For part of the film, times are from its start.
    let third = f.lines()[2].clone();
    let part = srt(f.project(), third.start, third.end());
    assert!(part.starts_with("1\n00:00:00,000 --> "), "{part}");
    assert_eq!(part.matches("-->").count(), 1);
    assert_eq!(srt(f.project(), Time::from_secs_f64(39.0), Time::from_secs_f64(40.0)), "");
}

#[test]
fn updating_settles_whatever_was_edited() {
    // A small generator, so failures repeat.
    let mut seed = 7u64;
    let mut random = move |below: usize| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((seed >> 33) as usize) % below.max(1)
    };
    for round in 0..400 {
        let mut f = film();
        f.update(false);
        for _ in 0..6 {
            let at = random(3000) as f64 / 100.0;
            let lines = f.lines();
            let footage = f.footage();
            let line = (!lines.is_empty()).then(|| lines[random(lines.len())].id);
            let clip = footage.get(random(footage.len())).map(|c| c.id);
            let edit = match (random(9), line, clip) {
                (0, ..) => Edit::Split { at, clips: vec![] },
                (1, _, Some(c)) if footage.len() > 1 => Edit::Delete { clips: vec![c], ripple: true },
                (2, _, Some(c)) => Edit::Trim { clip: c, edge: Edge::End, to: at },
                (3, Some(l), _) => Edit::SplitSubtitle { clip: l, words: 2, at: None },
                (4, Some(l), _) => Edit::Delete { clips: vec![l], ripple: false },
                (5, Some(l), _) => Edit::Move { clips: vec![l], by: at / 10.0 - 1.5, track: None },
                (6, _, Some(c)) => Edit::Move { clips: vec![c], by: at / 5.0 - 3.0, track: None },
                (7, _, Some(c)) => Edit::SetSpeed { clips: vec![c], speed: Some(1.0 + at / 30.0), reverse: None, ripple: true },
                (8, Some(l), _) => Edit::SetTitle { clips: vec![l], change: Box::new(TitleChange { text: Some("Quite other words".into()), ..Default::default() }) },
                _ => Edit::Freeze { at, length: Some(1.0), clip: None },
            };
            let _ = f.session.edit(&edit);
            f.project().validate().unwrap();
            if random(2) == 0 {
                f.update(false);
                let left = update(f.project(), &f.transcripts, false);
                assert!(left.is_empty(), "round {round}, after {edit:?}: {left:#?}\n{:#?}", f.lines().iter().map(|c| (c.id, c.start.as_secs_f64(), c.end().as_secs_f64(), c.title.clone().unwrap().text, c.spoken.clone())).collect::<Vec<_>>());
            }
        }
    }
}

#[test]
fn a_short_made_from_the_video_has_its_own_subtitles_with_words_put_right() {
    let mut f = film();
    f.update(false);
    let line = f.lines().into_iter().find(|c| c.title.as_ref().unwrap().text.contains("leaf log")).unwrap();
    let text = line.title.as_ref().unwrap().text.replace("leaf log", "Leaflog");
    let change = Box::new(TitleChange { text: Some(text), ..Default::default() });
    f.edit(Edit::SetTitle { clips: vec![line.id], change });
    // One taken out isn't in the short either.
    let gone = f.lines().into_iter().find(|c| c.start >= line.end()).unwrap();
    f.edit(Edit::Delete { clips: vec![gone.id], ripple: false });
    let before = f.project().clone();

    let (from, to) = (line.start.as_secs_f64(), gone.end().as_secs_f64());
    let transcripts = f.transcripts.clone();
    let make = Edit::MakeShort { ranges: vec![(from, to)], name: None };
    f.session.edit_then(&make, |p| Some(update(p, &transcripts, false).edit(false))).unwrap();
    f.project().validate().unwrap();
    assert!(f.project().on.is_some());
    assert!(f.texts().join(" ").contains("Leaflog"), "{:?}", f.texts());
    assert!(f.lines().iter().all(|c| c.end() <= f.project().duration() && c.id != line.id));
    assert!(f.lines().iter().all(|c| c.end().as_secs_f64() < gone.start.as_secs_f64() - from + 0.1), "{:?}", f.texts());
    assert_eq!(f.update(false), (0, 0), "they are up to date");

    // One step back undoes all of it.
    f.session.undo().unwrap();
    assert_eq!(f.project().tracks, before.tracks);
    assert!(f.project().shorts.is_empty());
}
