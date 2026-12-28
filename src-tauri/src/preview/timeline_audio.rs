//! The timeline's sound: every clip that plays sound (a video clip's own
//! sound, and everything on audio tracks) mixed into one stream at the output
//! format. Each clip gets a "voice", a decoder positioned in its media, that
//! lives while the clip is playing.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use super::audio::{AudioDecoder, AudioSource};
use super::decode::Error;
use super::stretch::Stretch;
use crate::project::{Clip, ClipId, Level, MediaId, Passage, Project, Prop, Speed, Time, Track, TrackId, TrackKind, TransitionKind, time::FLICKS_PER_SECOND};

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

/// Lowering tracks under the others, worked out in windows of 10 ms. It drops
/// just before the others are heard, so it hears a little ahead.
const WINDOWS_PER_SEC: u32 = 100;
/// How long it takes to drop, and how far ahead it hears, windows.
const DROP: i64 = 20;
/// How long after the others go quiet it stays down, so it doesn't come up
/// between words and sentences.
const HOLD: i64 = 80;
/// How long it takes to come back up.
const RISE: i64 = 60;
/// The others are heard when louder than this, in dBFS: as quiet as the
/// silences tool counts by default.
const HEARD_DB: f64 = -40.0;

/// Some tracks' sound held back until it is known how loud the others are.
struct Ducking {
    /// Those lowered, and by how many decibels.
    tracks: Vec<(TrackId, f64)>,
    channels: usize,
    /// Samples (of all channels) in a window.
    window: usize,
    /// Mixed but not given out yet, from window `next` on: the others', and
    /// each lowered track's.
    others: VecDeque<f32>,
    under: Vec<VecDeque<f32>>,
    /// The window given out next.
    next: i64,
    /// Whether the others are heard in each window from `considered` on.
    heard: VecDeque<bool>,
    considered: i64,
    /// The last one they were heard in, of those considered.
    last_heard: Option<i64>,
    /// How far down it is, 0 to 1.
    down: f64,
    /// Samples to leave out first, to start inside a window.
    skip: usize,
    /// Everything is mixed.
    ended: bool,
}

impl Ducking {
    /// `None` when no track is to be lowered, or none is heard over it.
    fn new(project: &Project, rate: u32, channels: u16) -> Option<Self> {
        let sounding = |t: &&Track| !t.muted && !t.clips.is_empty();
        let (under, over): (Vec<_>, Vec<_>) = project.tracks.iter().filter(sounding).partition(|t| t.duck > 0.0);
        if under.is_empty() || over.is_empty() {
            return None;
        }
        let channels = usize::from(channels);
        Some(Self {
            tracks: under.iter().map(|t| (t.id, t.duck)).collect(),
            channels,
            window: (rate / WINDOWS_PER_SEC) as usize * channels,
            others: VecDeque::new(),
            under: vec![VecDeque::new(); under.len()],
            next: 0,
            heard: VecDeque::new(),
            considered: 0,
            last_heard: None,
            down: 0.0,
            skip: 0,
            ended: false,
        })
    }

    /// Starts over, to give out from output position `at` on. Returns where
    /// to mix from: early enough that it is as far down there as when played
    /// from the start.
    fn seek(&mut self, at: i64) -> i64 {
        let frames = (self.window / self.channels) as i64;
        let first = (at / frames - HOLD - RISE).max(0);
        self.others.clear();
        self.under.iter_mut().for_each(VecDeque::clear);
        self.heard.clear();
        (self.next, self.considered) = (first, first);
        self.last_heard = None;
        self.down = 0.0;
        self.skip = (at - first * frames) as usize * self.channels;
        self.ended = false;
        first * frames
    }

    /// Takes the next of the mix, or with nothing, the end of it.
    fn push(&mut self, others: Vec<f32>, under: Vec<Vec<f32>>) {
        self.ended = others.is_empty();
        self.others.extend(others);
        for (held, new) in self.under.iter_mut().zip(under) {
            held.extend(new);
        }
        loop {
            let from = (self.considered - self.next) as usize * self.window + self.heard.len() * self.window;
            let to = (from + self.window).min(self.others.len());
            if to <= from || (to - from < self.window && !self.ended) {
                break;
            }
            let power = self.others.range(from..to).map(|s| f64::from(*s) * f64::from(*s)).sum::<f64>() / (to - from) as f64;
            self.heard.push_back(10.0 * power.log10() > HEARD_DB);
        }
    }

    /// Appends the windows that can be told about to `out`.
    fn give(&mut self, out: &mut Vec<f32>) {
        while !self.others.is_empty() {
            let ahead = self.next + DROP;
            if !self.ended && self.considered + self.heard.len() as i64 <= ahead {
                return;
            }
            while self.considered <= ahead
                && let Some(heard) = self.heard.pop_front()
            {
                if heard {
                    self.last_heard = Some(self.considered);
                }
                self.considered += 1;
            }
            let before = self.down;
            self.down = if self.last_heard.is_some_and(|w| w >= self.next - HOLD) {
                (before + 1.0 / DROP as f64).min(1.0)
            } else {
                (before - 1.0 / RISE as f64).max(0.0)
            };
            let samples = self.window.min(self.others.len());
            let mut mix: Vec<f32> = self.others.drain(..samples).collect();
            for ((_, duck), held) in self.tracks.iter().zip(&mut self.under) {
                let frames = held.drain(..samples).collect::<Vec<_>>();
                for (i, (m, s)) in mix.chunks_exact_mut(self.channels).zip(frames.chunks_exact(self.channels)).enumerate() {
                    let down = before + (self.down - before) * (i * self.channels) as f64 / self.window as f64;
                    let gain = 10f64.powf(-duck * down / 20.0) as f32;
                    m.iter_mut().zip(s).for_each(|(m, s)| *m += s * gain);
                }
            }
            let skip = self.skip.min(samples);
            self.skip -= skip;
            out.extend_from_slice(&mix[skip..]);
            self.next += 1;
        }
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
    /// When some tracks are lowered under the others.
    ducking: Option<Ducking>,
}

impl TimelineAudio {
    pub fn new(project: Arc<Project>, rate: u32, channels: u16) -> Self {
        let ducking = Ducking::new(&project, rate, channels);
        Self { project, rate, channels, position: 0, voices: HashMap::new(), silent: Vec::new(), ducking }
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

/// The next of the mix, before any track is lowered: one stretch of time.
struct Block {
    /// The tracks that are left alone.
    others: Vec<f32>,
    /// Each of [`Ducking::tracks`].
    under: Vec<Vec<f32>>,
}

impl TimelineAudio {
    /// Mixes the next block; `None` at the end.
    fn mix_block(&mut self) -> Result<Option<Block>, Error> {
        let end = self.samples(self.project.duration());
        if self.position >= end {
            return Ok(None);
        }
        let block = self.position;
        let block_end = (block + BLOCK_FRAMES).min(end);
        let silence = vec![0.0; (block_end - block) as usize * usize::from(self.channels)];
        let lowered: Vec<TrackId> = self.ducking.iter().flat_map(|d| &d.tracks).map(|(id, _)| *id).collect();
        let mut mixed = Block { under: vec![silence.clone(); lowered.len()], others: silence };

        let project = self.project.clone();
        for track in project.tracks.iter().filter(|t| !t.muted) {
            let mix = match lowered.iter().position(|id| *id == track.id) {
                Some(i) => &mut mixed.under[i],
                None => &mut mixed.others,
            };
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
                self.mix_clip(clip, &mixing, cs.max(block), ce.min(block_end), block, mix)?;
            }
        }
        // Close decoders for clips that finished before this block; ones that
        // just finished stay one block longer in case the next clip
        // continues them.
        let previous = block - BLOCK_FRAMES;
        self.voices.retain(|_, v| v.last_block >= previous);
        self.position = block_end;
        Ok(Some(mixed))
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
        if let Some(ducking) = &mut self.ducking {
            self.position = ducking.seek(self.position);
        }
        // Keep open decoders for a block (a nearby seek, e.g. scrubbing,
        // reuses them), then let the usual cleanup close unused ones.
        for voice in self.voices.values_mut() {
            voice.last_block = voice.last_block.min(self.position - 1);
            voice.played_to = voice.played_to.min(self.position);
        }
        Ok(())
    }

    fn read(&mut self, out: &mut Vec<f32>) -> Result<bool, Error> {
        let had = out.len();
        while out.len() == had {
            if self.ducking.as_ref().is_some_and(|d| d.ended) {
                return Ok(false);
            }
            let block = self.mix_block()?;
            match (&mut self.ducking, block) {
                (Some(ducking), block) => {
                    let (others, under) = block.map(|b| (b.others, b.under)).unwrap_or_default();
                    ducking.push(others, under);
                    ducking.give(out);
                }
                (None, Some(block)) => out.extend(block.others),
                (None, None) => return Ok(false),
            }
        }
        Ok(true)
    }
}
