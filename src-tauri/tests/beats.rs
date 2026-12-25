//! Cards timed to what is said: found in the transcripts, kept in line with
//! the cut, and drawn at their moments.

use std::sync::Arc;

use montague_lib::index::transcript::{Segment, Transcript, Word};
use montague_lib::preview::cards;
use montague_lib::project::beats::{Said, listen};
use montague_lib::project::changeset::Intent;
use montague_lib::project::session::{Edit, Probe, Session};
use montague_lib::project::subtitles::Transcripts;
use montague_lib::project::{Card, CardChange, CardLook, Clip, CueKey, MediaId, Motion, OnScreen, Project, Template, Time};

/// Said at a word every half second from the start.
const SAID: &str = "So every chapter ends with one question. Then you write one single line. And after that there is nothing else to do. Read more and forget less.";

struct Film {
    session: Session,
    transcripts: Transcripts,
    media: MediaId,
}

fn film() -> Film {
    let mut session = Session::default();
    let probe = Probe { path: "/media/talk.mp4".into(), duration: Time::from_secs_f64(30.0), has_video: true, has_audio: true, width: 1920, height: 1080, fps: 25.0, still: false, aspect: 16.0 / 9.0 };
    session.import(&[probe]).unwrap();
    let media = *session.project().media.keys().next().unwrap();
    let words: Vec<Word> = SAID.split_whitespace().enumerate().map(|(i, w)| Word { start: i as f64 * 0.5, end: i as f64 * 0.5 + 0.4, text: w.into(), p: 1.0 }).collect();
    let segments = vec![Segment { start: 0.0, end: 20.0, text: SAID.into(), words }];
    let transcripts = Transcripts::from([(media, Arc::new(Transcript { language: "en".into(), model: "test".into(), segments }))]);
    Film { session, transcripts, media }
}

fn card(template: Template, text: &str) -> Card {
    Card { text: text.into(), detail: String::new(), ..Card::new(template) }
}

impl Film {
    fn project(&self) -> &Project {
        self.session.project()
    }

    fn listen(&self, card: &Card, from: f64, to: f64) -> Said {
        listen(self.project(), &self.transcripts, card, from, to)
    }

    /// Adds `card` as it is said from `from` to `to`.
    fn add(&mut self, card: &Card, from: f64, to: f64) {
        let beats = Some(self.listen(card, from, to).beats);
        let change = CardChange { text: Some(card.text.clone()), detail: Some(String::new()), beats, ..Default::default() };
        self.session.edit(&Edit::AddCard { at: from, length: Some(to - from), template: card.template, card: change, cue: None }).unwrap();
    }

    fn cards(&self) -> Vec<Clip> {
        self.project().tracks.iter().flat_map(|t| &t.clips).filter(|c| c.card.is_some()).cloned().collect()
    }

    /// When the parts of the first card come on, on the timeline.
    fn times(&self) -> Vec<Option<f64>> {
        let clip = &self.cards()[0];
        let (track, clip) = self.project().clip(clip.id).unwrap();
        let start = clip.start.as_secs_f64();
        self.project().beat_times(track, clip).into_iter().map(|b| b.map(|b| ((start + b) * 1e3).round() / 1e3)).collect()
    }

    fn cut(&mut self, from: f64, to: f64) {
        let id = self.session.open_changeset("Cut", "test");
        self.session.propose(id, "Cut", Intent::CutSource { media: self.media, ranges: vec![(from, to)] }).unwrap();
        self.session.apply_changeset(id, None).unwrap();
    }
}

#[test]
fn the_parts_of_a_card_are_found_where_they_are_said() {
    let f = film();
    let times = |s: &Said| -> Vec<Option<f64>> { s.beats.iter().map(|b| b.map(|b| b.at.as_secs_f64())).collect() };
    let points = f.listen(&card(Template::List, "One question\nOne single line\nNothing else"), 0.0, 20.0);
    assert_eq!(times(&points), [Some(2.5), Some(5.0), Some(9.0)]);
    assert!((points.until - 9.9).abs() < 1e-6, "{points:?}");
    // One that isn't said doesn't stop the others from being found, in
    // whatever order they are said.
    let points = f.listen(&card(Template::List, "One question\nMarmalade sandwiches\n\nNothing else"), 0.0, 20.0);
    assert_eq!(times(&points), [Some(2.5), None, Some(9.0)]);
    let backwards = f.listen(&card(Template::List, "Nothing else\nOne question"), 0.0, 20.0);
    assert_eq!(backwards.beats.iter().flatten().count(), 1, "they come on in the order they are written");
    // Words, whatever their case and stops.
    let words = f.listen(&card(Template::Text, "READ more,\nforget less!"), 0.0, 20.0);
    assert_eq!(times(&words), [Some(11.0), Some(11.5), Some(12.5), Some(13.0)]);
    // Only what is said meanwhile.
    assert_eq!(f.listen(&card(Template::Text, "Read more. Forget less."), 0.0, 8.0).beats, []);
    assert_eq!(f.listen(&card(Template::Text, "Something else altogether"), 0.0, 20.0).beats, []);
    assert_eq!(f.listen(&card(Template::Text, ""), 0.0, 20.0).beats, []);
    assert_eq!(f.listen(&card(Template::Name, "One question"), 0.0, 20.0).beats, []);
}

#[test]
fn beats_follow_the_cut() {
    let mut f = film();
    f.add(&card(Template::List, "One question\nOne single line\nNothing else"), 2.0, 14.0);
    assert_eq!(f.times(), [Some(2.5), Some(5.0), Some(9.0)]);
    let whole = f.project().clone();

    // Speech before them goes, so they are sooner.
    f.cut(3.5, 4.5);
    assert_eq!(f.times(), [Some(2.5), Some(4.0), Some(8.0)]);
    // The words of one go: it is left to be between the others.
    f.cut(4.8, 6.3);
    let times = f.times();
    assert!(times[0].is_some() && times[1].is_none() && times[2].is_some(), "{times:?}");
    f.session.undo().unwrap();
    f.session.undo().unwrap();
    assert_eq!(f.project(), &whole);
    assert_eq!(f.times(), [Some(2.5), Some(5.0), Some(9.0)]);

    // Split, it is still one card, with the same moments.
    f.session.edit(&Edit::Split { at: 6.0, clips: vec![f.cards()[0].id] }).unwrap();
    let halves = f.cards();
    assert_eq!(halves.len(), 2);
    let (track, second) = f.project().clip(halves[1].id).unwrap();
    assert_eq!(f.project().beat_times(track, second).iter().flatten().count(), 3);
    f.session.undo().unwrap();

    // Kept with the project, and dropped by an unrelated place.
    let saved = serde_json::to_string(f.project()).unwrap();
    assert_eq!(&serde_json::from_str::<Project>(&saved).unwrap(), f.project());
    f.session.edit(&Edit::Move { clips: vec![f.cards()[0].id], by: 15.0, track: None }).unwrap();
    assert_eq!(f.times(), [None, None, None]);
}

#[test]
fn changing_the_words_keeps_the_beats_of_the_rest() {
    let mut f = film();
    f.add(&card(Template::List, "One question\nOne single line\nNothing else"), 2.0, 14.0);
    let id = f.cards()[0].id;
    let say = |f: &mut Film, text: &str| f.session.edit(&Edit::SetCard { clips: vec![id], change: CardChange { text: Some(text.into()), ..Default::default() } }).unwrap();
    say(&mut f, "One question?\nOne single line\nNothing else");
    assert_eq!(f.times(), [Some(2.5), Some(5.0), Some(9.0)]);
    say(&mut f, "One question?\nOne single line\nA new one\nNothing else");
    assert_eq!(f.times(), [Some(2.5), Some(5.0), None, Some(9.0)]);
    say(&mut f, "One single line\nA new one\nNothing else");
    assert_eq!(f.times(), [Some(5.0), None, Some(9.0)]);
    say(&mut f, "");
    assert!(f.cards()[0].card.as_ref().unwrap().beats.is_empty());
}

/// How much is drawn of a card with these beats, `since` seconds in.
fn ink(card: &Card, beats: &[Option<f64>], since: f64) -> u64 {
    let laid = cards::lay_out_timed(card, &CardLook::default(), beats, (640, 360));
    let frame = laid.draw(laid.pose(OnScreen { since, until: 60.0, comes: true, goes: true }), 1.0);
    frame.planes[0].data.iter().zip(&frame.alpha.as_ref().unwrap().data).filter(|&(&y, &a)| y > 120 && a > 100).count() as u64
}

#[test]
fn a_part_comes_on_at_its_beat_and_not_before() {
    let list = card(Template::List, "First\nSecond\nThird");
    for motion in [Motion::Calm, Motion::Snappy, Motion::None] {
        let list = Card { motion, ..list.clone() };
        let beats = [Some(1.0), Some(4.0), Some(8.0)];
        let at = |t| ink(&list, &beats, t);
        assert_eq!(at(0.9), 0, "{motion:?}: only the panel at first");
        let (one, two, three) = (at(3.9), at(7.9), at(12.0));
        assert!(0 < one && one < two && two < three, "{motion:?}: {one}, {two}, {three}");
        assert_eq!(at(2.5), one, "{motion:?}: and rests in between");
        // One without a beat is halfway between the two beside it.
        let gap = [Some(1.0), None, Some(8.0)];
        assert_eq!(ink(&list, &gap, 4.4), one, "{motion:?}");
        assert_eq!(ink(&list, &gap, 5.4), two, "{motion:?}");
        // Trailing ones follow on.
        assert_eq!(ink(&list, &[Some(1.0)], 5.0), three, "{motion:?}");
        // With none, as if there never were any.
        assert_eq!(ink(&list, &[None, None, None], 0.6), ink(&list, &[], 0.6), "{motion:?}");
    }
}

#[test]
fn it_is_only_drawn_again_when_something_moves() {
    let laid = cards::lay_out_timed(&card(Template::List, "First\nSecond"), &CardLook::default(), &[Some(1.0), Some(6.0)], (640, 360));
    let pose = |since| laid.pose(OnScreen { since, until: 60.0, comes: true, goes: true });
    assert_eq!(pose(2.0), pose(5.9));
    assert_ne!(pose(2.0), pose(6.1));
    assert_ne!(pose(1.1), pose(1.2));
    assert_eq!(pose(7.0), pose(40.0));
}

#[test]
fn a_card_remembers_the_cue_it_is_for() {
    let mut f = film();
    let script = f.session.add_script("Launch", "So every chapter ends with one question. _{list}_ Then you write one single line.").unwrap();
    let key = |text: &str| CueKey { script, text: text.into(), occurrence: 0 };
    let add = |f: &mut Film, cue: CueKey| f.session.edit(&Edit::AddCard { at: 1.0, length: None, template: Template::List, card: CardChange::default(), cue: Some(cue) });
    assert!(add(&mut f, key("no such cue")).is_err());
    add(&mut f, key("list")).unwrap();
    assert_eq!(f.project().made_for(&key("list")).map(|c| c.id).collect::<Vec<_>>(), [f.cards()[0].id]);
    f.session.undo().unwrap();
    assert_eq!(f.project().made_for(&key("list")).count(), 0);
}
