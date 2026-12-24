//! The timeline's sound: every clip that plays sound (a video clip's own
//! sound, and everything on audio tracks) mixed into one stream at the output
//! format. Each clip gets a "voice", a decoder positioned in its media, that
//! lives while the clip is playing.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use super::audio::{AudioDecoder, AudioSource};
use super::decode::Error;
use super::stretch::Stretch;
use crate::project::{Clip, ClipId, Level, MediaId, Passage, Project, Prop, Speed, Time, Track, TrackKind, TransitionKind, time::FLICKS_PER_SECOND};

/// Frames mixed per read.
const BLOCK_FRAMES: i64 = 1024;

/// How often a volume with keyframes is worked out, frames.
const GAIN_FRAMES: i64 = 64;

/// Frames read at a time to play backwards.
const BACKWARDS_FRAMES: i64 = 48_000;

/// A media file's sound at a speed.
struct Feed {
    decoder: AudioDecoder,
    speed: Speed,
    rate: u32,
    channels: u16,
    /// Keeps the pitch, at other than normal speed.
    stretch: Option<Stretch>,
    /// Backwards: the media sample it has come down to.
    down_to: i64,
}

impl Feed {
    /// Plays from media sample `at` on, or back from it.
    fn seek(&mut self, at: i64) -> Result<(), Error> {
        let times = self.speed.factor().abs();
        self.stretch = (times != 1.0).then(|| Stretch::new(times, self.rate, self.channels));
        self.down_to = at;
        if self.speed.reversed() { Ok(()) } else { self.decoder.seek(at as f64 / f64::from(self.rate)) }
    }

    /// Appends the next of it to `out`; false at the end.
    fn read(&mut self, out: &mut VecDeque<f32>) -> Result<bool, Error> {
        let mut chunk = Vec::new();
        let more = if self.speed.reversed() { self.read_back(&mut chunk)? } else { self.decoder.read(&mut chunk)? };
        match &mut self.stretch {
            None => out.extend(chunk),
            Some(stretch) => {
                let mut stretched = Vec::new();
                stretch.push(&chunk, &mut stretched);
                if !more {
                    stretch.finish(&mut stretched);
                }
                out.extend(stretched);
            }
        }
        Ok(more)
    }

    fn read_back(&mut self, out: &mut Vec<f32>) -> Result<bool, Error> {
        if self.down_to <= 0 {
            return Ok(false);
        }
        let from = (self.down_to - BACKWARDS_FRAMES).max(0);
        let ch = usize::from(self.channels);
        let wanted = (self.down_to - from) as usize * ch;
        self.decoder.seek(from as f64 / f64::from(self.rate))?;
        let mut forwards = Vec::with_capacity(wanted);
        while forwards.len() < wanted && self.decoder.read(&mut forwards)? {}
        // Silent past the end of the sound.
        forwards.resize(wanted, 0.0);
        out.extend(forwards.chunks_exact(ch).rev().flatten());
        self.down_to = from;
        Ok(true)
    }
}

struct Voice {
    media: MediaId,
    /// Output position of the last block this voice played in.
    last_block: i64,
    /// Output position it has played up to.
    played_to: i64,
    feed: Feed,
    /// Samples ready to play, starting at `next`: how many samples it takes
    /// to play the media up to there, or minus that, backwards.
    buffer: VecDeque<f32>,
    next: i64,
    ended: bool,
}

pub struct TimelineAudio {
    project: Arc<Project>,
    rate: u32,
    channels: u16,
    /// Output sample position on the timeline.
    position: i64,
    voices: HashMap<ClipId, Voice>,
    /// Clips whose media has no usable audio, so they aren't retried every
    /// block.
    silent: Vec<ClipId>,
}

impl TimelineAudio {
    pub fn new(project: Arc<Project>, rate: u32, channels: u16) -> Self {
        Self { project, rate, channels, position: 0, voices: HashMap::new(), silent: Vec::new() }
    }

    /// Sample index at timeline (or media) time `t`, rounding down.
    fn samples(&self, t: Time) -> i64 {
        (i128::from(t.0) * i128::from(self.rate)).div_euclid(i128::from(FLICKS_PER_SECOND)) as i64
    }

    /// A clip's first sample, counted as [`Voice::next`] is.
    fn first_sample(&self, clip: &Clip) -> i64 {
        let speed = clip.speed;
        let samples = |media: Time| if speed.is_normal() { self.samples(media) } else { self.samples(speed.timeline(media)) };
        if speed.reversed() { -samples(clip.source_out()) } else { samples(clip.source_in) }
    }

    fn plays_sound(&self, kind: TrackKind, clip: &Clip) -> bool {
        match kind {
            TrackKind::Audio => true,
            TrackKind::Video => clip.sound && self.project.has_sound(clip),
        }
    }

    /// How the sound of the clip at `i` on `track` comes on and goes off.
    fn mixing(&self, track: &Track, i: usize) -> Vec<Mixing> {
        let c = &track.clips[i];
        // Two halves of one recording that carries on through the cut.
        let mixing = |p: Passage, one: bool| {
            let dip = p.across && p.transition.kind == TransitionKind::Dip;
            let (from, to) = match (dip, p.entering) {
                (false, _) => (p.from, p.to),
                (true, true) => (c.start, p.to),
                (true, false) => (p.from, c.end()),
            };
            Mixing { from: self.samples(from), to: self.samples(to), entering: p.entering, even: p.across && !dip && !one }
        };
        let before = i.checked_sub(1).map(|p| &track.clips[p]);
        let entering = track.entering(i).map(|p| mixing(p, before.is_some_and(|b| b.runs_into(c))));
        let leaving = track.leaving(i).map(|p| mixing(p, track.clips.get(i + 1).is_some_and(|n| c.runs_into(n))));
        entering.into_iter().chain(leaving).collect()
    }

    /// Adds `clip`'s sound for output samples `[from, to)` into `mix`, which
    /// starts at output sample `block`.
    fn mix_clip(&mut self, clip: &Clip, mixing: &[Mixing], from: i64, to: i64, block: i64, mix: &mut [f32]) -> Result<(), Error> {
        let ch = usize::from(self.channels);
        let (clip_start, clip_end) = (self.samples(clip.start), self.samples(clip.end()));
        let (fade_in, fade_out) = (self.samples(clip.level.fade_in), self.samples(clip.level.fade_out));
        // Coming on before the media starts, there is nothing to hear yet; and
        // backwards, nothing once it is back there.
        let first = self.first_sample(clip);
        let (from, to) = if clip.speed.reversed() { (from, to.min(clip_start - first)) } else { (from.max(clip_start - first), to) };
        if from >= to {
            return Ok(());
        }
        let need = first + (from - clip_start);
        if !self.voices.contains_key(&clip.id) {
            // A clip continuing the same media where another just left off
            // (a split, or a cut that removed nothing between): hand that
            // voice over instead of opening and seeking a new decoder.
            // Halves at a speed can round to a sample apart.
            let slack = if clip.speed.is_normal() { 0 } else { 1 };
            let carries_on = |v: &Voice| v.media == clip.media && v.feed.speed == clip.speed && (v.next - need).abs() <= slack;
            let handover = self.voices.iter().find(|(_, v)| carries_on(v) && v.played_to <= from).map(|(id, _)| *id);
            if let Some(old) = handover {
                let mut voice = self.voices.remove(&old).expect("found above");
                voice.next = need;
                self.voices.insert(clip.id, voice);
            }
        }
        if !self.voices.contains_key(&clip.id) {
            let Some(media) = self.project.media.get(&clip.media) else { return Ok(()) };
            match AudioDecoder::open_aligned(&media.path, self.rate, self.channels) {
                Ok(Some((decoder, _))) => {
                    let voice = Voice {
                        media: clip.media,
                        last_block: block,
                        played_to: from,
                        feed: Feed { decoder, speed: clip.speed, rate: self.rate, channels: self.channels, stretch: None, down_to: 0 },
                        buffer: VecDeque::new(),
                        next: i64::MIN,
                        ended: false,
                    };
                    self.voices.insert(clip.id, voice);
                }
                // No audio, or unreadable: this clip is silent; others play.
                Ok(None) | Err(_) => {
                    self.silent.push(clip.id);
                    return Ok(());
                }
            }
        }
        let voice = self.voices.get_mut(&clip.id).expect("inserted above");
        voice.last_block = block;
        voice.played_to = to;
        if voice.next != need {
            // Not where this clip continues (first use, or after a seek).
            voice.feed.seek((need.abs() as f64 * clip.speed.factor().abs()).round() as i64)?;
            voice.buffer.clear();
            voice.next = need;
            voice.ended = false;
        }
        let frames = (to - from) as usize;
        while voice.buffer.len() < frames * ch && !voice.ended {
            voice.ended = !voice.feed.read(&mut voice.buffer)?;
        }
        let available = (voice.buffer.len() / ch).min(frames);
        let offset = (from - block) as usize * ch;
        let played = mix[offset..offset + available * ch].chunks_exact_mut(ch);
        let length = clip_end - clip_start;
        // The volume, worked out every so often and even in between.
        let gain_at = |sample: i64| {
            let at = Time((i128::from(sample) * i128::from(FLICKS_PER_SECOND) / i128::from(self.rate)) as i64);
            Level { gain: clip.keys.value(Prop::Gain, at).unwrap_or(clip.level.gain), ..clip.level }.factor()
        };
        let changes = clip.keys.has(Prop::Gain);
        let mut gains = (gain_at(from - clip_start), 0.0);
        for (i, frame) in played.enumerate() {
            // How far into its fades the clip is, counting from either end.
            let at = from - clip_start + i as i64;
            let step = at.rem_euclid(GAIN_FRAMES);
            if changes && (i == 0 || step == 0) {
                let start = at - step;
                gains = (gain_at(start), gain_at(start + GAIN_FRAMES));
            }
            let gain = if changes { gains.0 + (gains.1 - gains.0) * step as f64 / GAIN_FRAMES as f64 } else { gains.0 };
            let fade = ramp(at, fade_in).min(ramp(length - at, fade_out));
            let mixed: f64 = mixing.iter().map(|m| m.at(from + i as i64)).product();
            let k = (gain * fade * mixed) as f32;
            for (m, s) in frame.iter_mut().zip(voice.buffer.drain(..ch)) {
                *m += s * k;
            }
        }
        voice.next += frames as i64;
        // Past the end of the media's audio: the rest is silence.
        let extra = (frames - available) * ch;
        voice.buffer.drain(..extra.min(voice.buffer.len()));
        Ok(())
    }
}

/// How loud a fade `len` samples long is `at` samples into it.
fn ramp(at: i64, len: i64) -> f64 {
    if len <= 0 || at >= len { 1.0 } else { at.max(0) as f64 / len as f64 }
}

/// What a transition does to a clip's sound, over output samples.
struct Mixing {
    from: i64,
    to: i64,
    entering: bool,
    /// Mixed with another sound: both a little louder half way, so together
    /// they stay as loud.
    even: bool,
}

impl Mixing {
    /// What it multiplies the sample at `position` by.
    fn at(&self, position: i64) -> f64 {
        let on = ramp(position - self.from, self.to - self.from);
        let k = if self.entering { on } else { 1.0 - on };
        if self.even { (k * std::f64::consts::FRAC_PI_2).sin() } else { k }
    }
}

impl AudioSource for TimelineAudio {
    fn seek(&mut self, t: f64) -> Result<(), Error> {
        self.position = self.samples(Time::from_secs_f64(t.max(0.0)));
        // Keep open decoders for a block (a nearby seek, e.g. scrubbing,
        // reuses them), then let the usual cleanup close unused ones.
        for voice in self.voices.values_mut() {
            voice.last_block = voice.last_block.min(self.position - 1);
            voice.played_to = voice.played_to.min(self.position);
        }
        Ok(())
    }

    fn read(&mut self, out: &mut Vec<f32>) -> Result<bool, Error> {
        let end = self.samples(self.project.duration());
        if self.position >= end {
            return Ok(false);
        }
        let block = self.position;
        let block_end = (block + BLOCK_FRAMES).min(end);
        let ch = usize::from(self.channels);
        let mut mix = vec![0.0; (block_end - block) as usize * ch];

        let project = self.project.clone();
        for track in project.tracks.iter().filter(|t| !t.muted) {
            // A transition can keep the clip before these on a little longer.
            let first = track.clips.partition_point(|c| self.samples(c.end()) <= block).saturating_sub(1);
            for (i, clip) in track.clips.iter().enumerate().skip(first) {
                let (from, to) = track.shown(i);
                let (cs, ce) = (self.samples(from), self.samples(to));
                if cs >= block_end {
                    break;
                }
                if ce <= block || !self.plays_sound(track.kind, clip) || self.silent.contains(&clip.id) {
                    continue;
                }
                let mixing = self.mixing(track, i);
                self.mix_clip(clip, &mixing, cs.max(block), ce.min(block_end), block, &mut mix)?;
            }
        }
        // Close decoders for clips that finished before this block; ones that
        // just finished stay one block longer in case the next clip
        // continues them.
        let previous = block - BLOCK_FRAMES;
        self.voices.retain(|_, v| v.last_block >= previous);
        out.extend(mix);
        self.position = block_end;
        Ok(true)
    }
}
