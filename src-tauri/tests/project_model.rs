//! Property tests for the project model, driven by a small seeded generator
//! (no property-testing dependency). Each test runs many random cases; a
//! failure prints the seed, and `MONTAGUE_SEED=<n>` reruns just that case.

use std::path::PathBuf;

use montague_lib::project::edit::{self, Edge};
use montague_lib::project::store;
use montague_lib::project::{ClipId, History, MediaId, Op, Project, Rate, Speed, Time, TrackId, TrackKind, Transaction};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }

    /// Mostly on the frame grid, sometimes anywhere, as edits from audio
    /// (sample-accurate) or agents would be.
    fn time(&mut self, max: Time, rate: Rate) -> Time {
        if self.chance(80) {
            let frames = max.frames(rate).max(1) as u64;
            Time::from_frames(self.below(frames + 1) as i64, rate)
        } else {
            Time(self.below(max.0.max(1) as u64 + 1) as i64)
        }
    }
}

fn cases() -> Vec<u64> {
    match std::env::var("MONTAGUE_SEED") {
        Ok(seed) => vec![seed.parse().expect("MONTAGUE_SEED is a number")],
        Err(_) => (1..=300u64).map(|i| i.wrapping_mul(0x9E37_79B9_7F4A_7C15)).collect(),
    }
}

fn run(name: &str, mut case: impl FnMut(&mut Rng)) {
    for seed in cases() {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| case(&mut Rng(seed))));
        if result.is_err() {
            panic!("{name} failed; rerun with MONTAGUE_SEED={seed}");
        }
    }
}

const RATE: Rate = Rate { num: 30, den: 1 };

fn secs(s: i64) -> Time {
    Time::from_frames(s * 30, RATE)
}

fn apply(project: &mut Project, ops: Vec<Op>) {
    project.apply_all(ops).expect("valid edit");
}

/// Three media files and two video tracks plus an audio track, with a few
/// clips appended.
fn random_project(rng: &mut Rng) -> Project {
    let mut p = Project::default();
    let mut media = Vec::new();
    for i in 0..3 {
        let duration = secs(2 + rng.below(20) as i64) + Time(rng.below(1000) as i64);
        let op = edit::add_media(&p, PathBuf::from(format!("/clips/{i}.mp4")), duration, true, i != 2);
        let Op::AddMedia { media: m } = &op else { unreachable!() };
        media.push(m.id);
        apply(&mut p, vec![op]);
    }
    for (i, kind) in [TrackKind::Video, TrackKind::Video, TrackKind::Audio].into_iter().enumerate() {
        let op = edit::add_track(&p, kind, format!("T{i}"), i);
        apply(&mut p, vec![op]);
    }
    for _ in 0..rng.below(6) {
        random_append(rng, &mut p, &media);
    }
    p
}

/// In a fixed order (ids are random, so map order would vary between runs
/// and break seed reproduction).
fn media_ids(p: &Project) -> Vec<MediaId> {
    let mut media: Vec<_> = p.media.values().collect();
    media.sort_by(|a, b| a.path.cmp(&b.path));
    media.into_iter().map(|m| m.id).collect()
}

fn random_track(rng: &mut Rng, p: &Project) -> TrackId {
    p.tracks[rng.below(p.tracks.len() as u64) as usize].id
}

fn random_clip(rng: &mut Rng, p: &Project) -> Option<ClipId> {
    let clips: Vec<ClipId> = p.tracks.iter().flat_map(|t| t.clips.iter().map(|c| c.id)).collect();
    (!clips.is_empty()).then(|| clips[rng.below(clips.len() as u64) as usize])
}

fn random_append(rng: &mut Rng, p: &mut Project, media: &[MediaId]) {
    let track = random_track(rng, p);
    let m = media[rng.below(media.len() as u64) as usize];
    if let Ok(Op::AddClip { track, mut clip }) = edit::append(p, track, m) {
        // Leave a gap before it half the time, and use part of the media.
        if rng.chance(50) {
            clip.start += rng.time(secs(3), RATE);
        }
        let cut = rng.time(clip.duration, RATE);
        if cut < clip.duration {
            clip.source_in = cut;
            clip.duration -= cut;
        }
        // May fail: media without audio on the audio track.
        let _ = p.apply_all(vec![Op::AddClip { track, clip }]);
    }
}

/// A random edit. Some are invalid on purpose (overlaps, bad ranges).
fn random_edit(rng: &mut Rng, p: &mut Project) -> Vec<Op> {
    let end = p.duration() + secs(2);
    match rng.below(7) {
        0 => {
            let track = random_track(rng, p);
            let m = media_ids(p)[rng.below(3) as usize];
            edit::append(p, track, m).map(|op| vec![op]).unwrap_or_default()
        }
        1 => match random_clip(rng, p) {
            Some(id) => {
                let at = rng.time(end, RATE);
                edit::split(p, id, at).unwrap_or_default()
            }
            None => Vec::new(),
        },
        2 => {
            let a = rng.time(end, RATE);
            let b = rng.time(end, RATE);
            edit::ripple_delete(p, a.min(b), a.max(b)).unwrap()
        }
        3 => match random_clip(rng, p) {
            // Move, possibly to another track, possibly overlapping.
            Some(id) => {
                let (_, c) = p.clip(id).unwrap();
                let mut clip = c.clone();
                clip.start = rng.time(end, RATE);
                vec![Op::SetClip { track: random_track(rng, p), clip }]
            }
            None => Vec::new(),
        },
        4 => match random_clip(rng, p) {
            // Trim, sometimes past the media's end.
            Some(id) => {
                let (track, c) = p.clip(id).unwrap();
                let mut clip = c.clone();
                clip.duration = rng.time(secs(10), RATE);
                vec![Op::SetClip { track: track.id, clip }]
            }
            None => Vec::new(),
        },
        5 => match random_clip(rng, p) {
            // Detach sound, sometimes onto a video track (rejected) or where
            // the audio track is already busy (rejected).
            Some(id) => {
                let track = random_track(rng, p);
                edit::detach_sound(p, id, track).unwrap_or_default()
            }
            None => Vec::new(),
        },
        _ => random_clip(rng, p).map(|id| vec![Op::RemoveClip { id }]).unwrap_or_default(),
    }
}

/// What is on each track at `t`: the media, source time and whether the
/// clip plays its sound.
fn content(p: &Project, t: Time) -> Vec<Option<(MediaId, Time, bool)>> {
    p.tracks.iter().map(|tr| tr.clip_at(t).map(|c| (c.media, c.source_at(t).unwrap(), c.sound))).collect()
}

/// What plays at `t`, whatever track it is on: the top picture, and every
/// sound in the mix.
type Source = (MediaId, Time);

fn audiovisual(p: &Project, t: Time) -> (Option<Source>, Vec<Source>) {
    let picture = p
        .tracks
        .iter()
        .filter(|tr| tr.kind == TrackKind::Video)
        .find_map(|tr| tr.clip_at(t).map(|c| (c.media, c.source_at(t).unwrap())));
    let mut sound: Vec<_> = p
        .tracks
        .iter()
        .filter_map(|tr| tr.clip_at(t))
        .filter(|c| c.sound && p.media[&c.media].has_audio)
        .map(|c| (c.media, c.source_at(t).unwrap()))
        .collect();
    sound.sort();
    (picture, sound)
}

/// Times worth probing: every clip boundary, either side of it, and some
/// random ones.
fn probes(rng: &mut Rng, p: &Project) -> Vec<Time> {
    let mut ts: Vec<Time> = p
        .tracks
        .iter()
        .flat_map(|t| t.clips.iter())
        .flat_map(|c| [c.start, c.end()])
        .flat_map(|t| [t - Time(1), t, t + Time(1)])
        .filter(|t| *t >= Time::ZERO)
        .collect();
    let end = p.duration() + secs(1);
    ts.extend((0..50).map(|_| rng.time(end, RATE)));
    ts
}

#[test]
fn every_edit_keeps_the_model_valid_and_undo_restores_it_exactly() {
    let (mut applied_total, mut rejected_total) = (0, 0);
    run("undo/redo", |rng| {
        let mut p = random_project(rng);
        let original = p.clone();
        let mut history = History::default();
        let mut states = vec![p.clone()];
        for _ in 0..40 {
            let ops = random_edit(rng, &mut p);
            if ops.is_empty() {
                continue;
            }
            let before = p.clone();
            match history.apply(&mut p, Transaction { label: "edit".into(), on: None, ops }) {
                Ok(()) => {
                    applied_total += 1;
                    p.validate().expect("valid after an edit");
                    states.push(p.clone());
                }
                Err(_) => {
                    rejected_total += 1;
                    assert_eq!(p, before, "a failed edit left changes behind");
                }
            }
        }
        // Undo walks back through every state exactly, then redo forward.
        for expected in states.iter().rev().skip(1) {
            history.undo(&mut p).expect("undo");
            assert_eq!(&p, expected, "undo did not restore the earlier state");
        }
        assert!(!history.can_undo());
        assert_eq!(p, original);
        for expected in states.iter().skip(1) {
            history.redo(&mut p).expect("redo");
            assert_eq!(&p, expected, "redo did not restore the later state");
        }
    });
    // Guard against a vacuous pass: most cases must do real work, and the
    // rejection path must be exercised too.
    let cases = cases().len();
    assert!(applied_total >= cases * 10, "only {applied_total} edits applied over {cases} cases");
    assert!(rejected_total >= cases, "only {rejected_total} edits rejected over {cases} cases");
}

/// Edits to several timelines, with others opened in between, undo and redo
/// exactly, and each opens the timeline it was on.
#[test]
fn edits_to_several_timelines_undo_on_their_own() {
    use montague_lib::project::{Short, ShortId};
    let (mut applied_total, mut shorts_total) = (0, 0);
    run("several timelines", |rng| {
        let mut p = random_project(rng);
        let mut history = History::default();
        let mut states = vec![p.clone()];
        for _ in 0..40 {
            // The user opens another, which is no edit.
            let any = |rng: &mut Rng, p: &Project| (!p.shorts.is_empty() && rng.chance(70)).then(|| p.shorts[rng.below(p.shorts.len() as u64) as usize].id);
            if rng.chance(40) {
                let to = any(rng, &p);
                p.open(to).unwrap();
            }
            let ops = match rng.below(12) {
                0 | 1 => {
                    let id = ShortId(p.new_id());
                    let tracks = [TrackKind::Video, TrackKind::Audio].map(|k| montague_lib::project::Track::new(TrackId(p.new_id()), k, "T")).to_vec();
                    let short = Short { id, name: "S".into(), thumbnail: rng.below(2) == 0, settings: p.settings.clone(), tracks };
                    vec![Op::AddShort { index: rng.below(p.shorts.len() as u64 + 1) as usize, short }, Op::Open { short: Some(id) }]
                }
                2 => match any(rng, &p) {
                    // Refused while it is open.
                    Some(id) => vec![Op::RemoveShort { id }],
                    None => Vec::new(),
                },
                3 => match any(rng, &p) {
                    Some(id) => vec![Op::RenameShort { id, name: rng.below(100).to_string() }, Op::Open { short: None }],
                    None => Vec::new(),
                },
                _ => random_edit(rng, &mut p),
            };
            if ops.is_empty() {
                continue;
            }
            let before = p.clone();
            let on = p.on;
            match history.apply(&mut p, Transaction { label: "edit".into(), on, ops }) {
                Ok(()) => {
                    applied_total += 1;
                    p.validate().expect("valid after an edit");
                    states.push(p.clone());
                }
                Err(_) => assert_eq!(p, before, "a failed edit left changes behind"),
            }
        }
        shorts_total += p.shorts.len();
        // The same project whichever timeline is open.
        let same = |a: &Project, b: &Project| {
            let mut a = a.clone();
            a.open(b.on).unwrap();
            assert_eq!(&a, b);
        };
        for expected in states.iter().rev().skip(1) {
            // Wherever the user is by then.
            p.open(None).unwrap();
            history.undo(&mut p).expect("undo");
            same(&p, expected);
        }
        for expected in states.iter().skip(1) {
            p.open(None).unwrap();
            history.redo(&mut p).expect("redo");
            assert_eq!(&p, expected, "redo ends where the edit did");
        }
    });
    let cases = cases().len();
    assert!(applied_total >= cases * 10 && shorts_total >= cases, "{applied_total} edits and {shorts_total} shorts over {cases} cases");
}

#[test]
fn ripple_delete_removes_the_range_and_shifts_the_rest_unchanged() {
    run("ripple delete", |rng| {
        let mut p = random_project(rng);
        let end = p.duration() + secs(1);
        let (a, b) = (rng.time(end, RATE), rng.time(end, RATE));
        let (start, stop) = (a.min(b), a.max(b));
        let before = p.clone();
        let ops = edit::ripple_delete(&p, start, stop).unwrap();
        apply(&mut p, ops);
        p.validate().unwrap();

        let len = stop - start;
        for t in probes(rng, &before) {
            if t >= start && t < stop {
                continue;
            }
            let mapped = if t < start { t } else { t - len };
            assert_eq!(content(&before, t), content(&p, mapped), "content at {t} moved to {mapped}");
        }
        // A track ends where its last clip ends. Clips wholly inside the
        // range are gone; every other clip end maps through the cut.
        let map_end = |e: Time| if e <= start { e } else if e <= stop { start } else { e - len };
        for (old, new) in before.tracks.iter().zip(&p.tracks) {
            let expected = old
                .clips
                .iter()
                .filter(|c| !(c.start >= start && c.end() <= stop))
                .map(|c| map_end(c.end()))
                .max()
                .unwrap_or(Time::ZERO);
            assert_eq!(new.end(), expected, "track {} length", old.name);
        }
    });
}

#[test]
fn split_changes_nothing_you_can_see() {
    run("split", |rng| {
        let mut p = random_project(rng);
        if random_clip(rng, &p).is_none() {
            let op = edit::append(&p, p.tracks[0].id, media_ids(&p)[0]).unwrap();
            apply(&mut p, vec![op]);
        }
        let id = random_clip(rng, &p).unwrap();
        let (_, c) = p.clip(id).unwrap();
        let (lo, hi) = (c.start, c.end());
        let at = Time(lo.0 + 1 + rng.below((hi.0 - lo.0 - 1).max(1) as u64) as i64);
        let before = p.clone();
        let ops = edit::split(&p, id, at).unwrap();
        apply(&mut p, ops);
        p.validate().unwrap();
        for t in probes(rng, &before) {
            assert_eq!(content(&before, t), content(&p, t), "content at {t}");
        }
    });
}

#[test]
fn detaching_sound_changes_nothing_you_see_or_hear() {
    run("detach sound", |rng| {
        let mut p = random_project(rng);
        // A clean audio track to detach onto, and a clip with sound.
        let op = edit::add_track(&p, TrackKind::Audio, "Detached", p.tracks.len());
        let Op::AddTrack { track: ref t, .. } = op else { unreachable!() };
        let audio = t.id;
        apply(&mut p, vec![op]);
        let video = p.tracks[0].id;
        let op = edit::append(&p, video, media_ids(&p)[0]).unwrap();
        let Op::AddClip { clip: ref c, .. } = op else { unreachable!() };
        let id = c.id;
        apply(&mut p, vec![op]);

        let before = p.clone();
        let ops = edit::detach_sound(&p, id, audio).unwrap();
        apply(&mut p, ops);
        p.validate().unwrap();
        assert!(!p.clip(id).unwrap().1.sound);
        for t in probes(rng, &before) {
            assert_eq!(audiovisual(&before, t), audiovisual(&p, t), "at {t}");
        }
        // Detaching twice is refused rather than doubling the sound.
        assert!(edit::detach_sound(&p, id, audio).is_err());
    });
}

#[test]
fn saved_projects_load_back_identical() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("montague-project-tests");
    run("save/load", |rng| {
        let mut p = random_project(rng);
        for _ in 0..10 {
            let ops = random_edit(rng, &mut p);
            let _ = p.apply_all(ops);
        }
        let path = dir.join(format!("case-{}.montague", rng.next()));
        store::save(&p, &path).unwrap();
        assert_eq!(store::load(&path).unwrap(), p);
        std::fs::remove_dir_all(&path).unwrap();
    });
}

#[test]
fn loading_rejects_newer_formats_and_inconsistent_files() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("montague-project-tests").join("bad.montague");
    std::fs::create_dir_all(&dir).unwrap();
    let mut p = random_project(&mut Rng(7));
    p.version = 99;
    store::save(&p, &dir).unwrap();
    assert!(matches!(store::load(&dir), Err(store::StoreError::UnsupportedVersion(99))));

    // One from an older version is of this one from then on.
    p.version = 2;
    store::save(&p, &dir).unwrap();
    assert_eq!(store::load(&dir).unwrap().version, montague_lib::project::model::FORMAT_VERSION);

    // Two clips overlapping on one track, as a hand-edited file might have.
    let mut p = random_project(&mut Rng(7));
    let track = p.tracks[0].id;
    let m = *p.media.keys().next().unwrap();
    for _ in 0..2 {
        let op = edit::append(&p, track, m).unwrap();
        apply(&mut p, vec![op]);
    }
    let n = p.tracks[0].clips.len();
    p.tracks[0].clips[n - 1].start = p.tracks[0].clips[n - 2].start;
    store::save(&p, &dir).unwrap();
    assert!(matches!(store::load(&dir), Err(store::StoreError::Invalid(_))));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn clips_at_any_speed_split_trim_and_restore_without_drifting() {
    run("speeds", |rng| {
        let mut p = random_project(rng);
        let id = {
            let track = p.tracks.iter().find(|t| t.kind == TrackKind::Video).unwrap().id;
            let media = media_ids(&p).into_iter().find(|m| p.media[m].has_video).unwrap();
            let op = edit::append(&p, track, media).unwrap();
            let Op::AddClip { track, clip } = op else { unreachable!() };
            let speed = Speed(if rng.below(2) == 0 { 1 } else { -1 } * (100 + rng.below(9901) as i32));
            let clip = montague_lib::project::Clip { duration: speed.timeline(clip.duration), speed, ..clip };
            let id = clip.id;
            apply(&mut p, vec![Op::AddClip { track, clip }]);
            id
        };
        let whole = p.clip(id).unwrap().1.clone();
        let close = |a: Time, b: Time| (a - b).0.abs() <= 3;
        for _ in 0..4 {
            let (_, c) = p.clip(id).unwrap();
            if c.duration.0 < 10 {
                break;
            }
            let at = Time(c.start.0 + 1 + rng.below((c.duration.0 - 2) as u64) as i64);
            let ops = edit::split(&p, id, at).unwrap();
            apply(&mut p, ops);
            p.validate().unwrap();
        }
        let track = p.clip(id).unwrap().0.clone();
        let pieces: Vec<_> = track.clips.iter().filter(|c| c.start >= whole.start).collect();
        assert!(pieces.windows(2).all(|w| w[0].runs_into(w[1])), "{pieces:?}");
        for c in &pieces {
            for t in [c.start, Time((c.start.0 + c.end().0) / 2), c.end() - Time(1)] {
                assert!(close(c.media_at(t), whole.media_at(t)), "{} at {t}: {} not {}", whole.speed.0, c.media_at(t), whole.media_at(t));
            }
        }
        // Trimmed right in and back out, it reaches the media's ends again.
        let last = pieces.last().unwrap().id;
        for (edge, to) in [(Edge::Start, Time(i64::MAX / 4)), (Edge::Start, Time::ZERO), (Edge::End, Time::ZERO), (Edge::End, Time(i64::MAX / 4))] {
            if let Some(op) = edit::trim(&p, last, edge, to, Time(1)).unwrap() {
                apply(&mut p, vec![op]);
                p.validate().unwrap();
            }
        }
        let c = p.clip(last).unwrap().1;
        let reached = if c.speed.reversed() { c.source_in } else { p.media[&c.media].duration - c.source_out() };
        assert!(reached.0 <= i64::from(c.speed.0.abs()) / 1000 + 3, "{reached} left at {}", c.speed.0);
    });
}

#[test]
fn any_clips_can_change_speed_together() {
    let (done, refused) = (std::cell::Cell::new(0), std::cell::Cell::new(0));
    run("retime", |rng| {
        let mut p = random_project(rng);
        let mut picked = std::collections::BTreeMap::new();
        for c in p.tracks.iter().filter(|t| !t.locked).flat_map(|t| &t.clips) {
            if rng.below(2) == 0 && !p.is_still(c) && !c.speed.frozen() {
                let speed = Speed(if rng.below(2) == 0 { 1 } else { -1 } * (100 + rng.below(9901) as i32));
                picked.insert(c.id, speed);
            }
        }
        let before = p.clone();
        let frame = p.settings.rate.frame();
        let Some(ops) = edit::retime(&p, &picked) else {
            let length = |(&id, speed): (&ClipId, &Speed)| speed.timeline(p.clip(id).unwrap().1.source_out() - p.clip(id).unwrap().1.source_in);
            assert!(picked.iter().map(length).any(|l| l < frame), "refused though none is too short");
            refused.set(refused.get() + 1);
            return;
        };
        apply(&mut p, ops);
        p.validate().unwrap();
        done.set(done.get() + usize::from(!picked.is_empty()));
        for (&id, &speed) in &picked {
            let (old, new) = (before.clip(id).unwrap().1, p.clip(id).expect("a picked clip is never lost").1);
            assert_eq!(new.speed, speed);
            let off = speed.timeline(old.source_out() - old.source_in) - new.duration;
            assert!(off.0.abs() <= 2 * frame.0, "{off} off at {}", speed.0);
        }
    });
    assert!(done.get() > refused.get(), "{} done, {} refused", done.get(), refused.get());
}
