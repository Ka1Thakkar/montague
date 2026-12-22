//! The timeline's sound: every clip that plays sound (a video clip's own
//! sound, and everything on audio tracks) mixed into one stream at the output
//! format. Each clip gets a "voice", a decoder positioned in its media, that
//! lives while the clip is playing.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use super::audio::{AudioDecoder, AudioSource};
use super::decode::Error;
use crate::project::{Clip, ClipId, MediaId, Project, Time, TrackKind, time::FLICKS_PER_SECOND};

/// Frames mixed per read.
const BLOCK_FRAMES: i64 = 1024;

struct Voice {
    media: MediaId,
    /// Output position of the last block this voice played in.
    last_block: i64,
    decoder: AudioDecoder,
    /// Decoded samples starting at source sample `next`.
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

    fn plays_sound(&self, kind: TrackKind, clip: &Clip) -> bool {
        match kind {
            TrackKind::Audio => true,
            TrackKind::Video => clip.sound && self.project.media.get(&clip.media).is_some_and(|m| m.has_audio),
        }
    }

    /// Adds `clip`'s sound for output samples `[from, to)` into `mix`, which
    /// starts at output sample `block`.
    fn mix_clip(&mut self, clip: &Clip, from: i64, to: i64, block: i64, mix: &mut [f32]) -> Result<(), Error> {
        let ch = usize::from(self.channels);
        let (clip_start, clip_end) = (self.samples(clip.start), self.samples(clip.end()));
        let (fade_in, fade_out) = (self.samples(clip.level.fade_in), self.samples(clip.level.fade_out));
        let need = self.samples(clip.source_in) + (from - clip_start);
        if !self.voices.contains_key(&clip.id) {
            // A clip continuing the same media where another just left off
            // (a split, or a cut that removed nothing between): hand that
            // voice over instead of opening and seeking a new decoder.
            let handover = self
                .voices
                .iter()
                .find(|(_, v)| v.media == clip.media && v.next == need && v.last_block < block)
                .map(|(id, _)| *id);
            if let Some(old) = handover {
                let voice = self.voices.remove(&old).expect("found above");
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
                        decoder,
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
        let rate = f64::from(self.rate);
        let voice = self.voices.get_mut(&clip.id).expect("inserted above");
        voice.last_block = block;
        if voice.next != need {
            // Not where this clip continues (first use, or after a seek).
            voice.decoder.seek(need as f64 / rate)?;
            voice.buffer.clear();
            voice.next = need;
            voice.ended = false;
        }
        let frames = (to - from) as usize;
        let mut chunk = Vec::new();
        while voice.buffer.len() < frames * ch && !voice.ended {
            chunk.clear();
            voice.ended = !voice.decoder.read(&mut chunk)?;
            voice.buffer.extend(&chunk);
        }
        let available = (voice.buffer.len() / ch).min(frames);
        let offset = (from - block) as usize * ch;
        let played = mix[offset..offset + available * ch].chunks_exact_mut(ch);
        let (gain, length) = (clip.level.factor(), clip_end - clip_start);
        for (i, frame) in played.enumerate() {
            // How far into its fades the clip is, counting from either end.
            let at = from - clip_start + i as i64;
            let fade = ramp(at, fade_in).min(ramp(length - at, fade_out));
            let k = (gain * fade) as f32;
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
    if at >= len { 1.0 } else { at as f64 / len as f64 }
}

impl AudioSource for TimelineAudio {
    fn seek(&mut self, t: f64) -> Result<(), Error> {
        self.position = self.samples(Time::from_secs_f64(t.max(0.0)));
        // Keep open decoders for a block (a nearby seek, e.g. scrubbing,
        // reuses them), then let the usual cleanup close unused ones.
        for voice in self.voices.values_mut() {
            voice.last_block = voice.last_block.min(self.position - 1);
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
            let first = track.clips.partition_point(|c| self.samples(c.end()) <= block);
            for clip in &track.clips[first..] {
                let (cs, ce) = (self.samples(clip.start), self.samples(clip.end()));
                if cs >= block_end {
                    break;
                }
                if ce <= block || !self.plays_sound(track.kind, clip) || self.silent.contains(&clip.id) {
                    continue;
                }
                self.mix_clip(clip, cs.max(block), ce.min(block_end), block, &mut mix)?;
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
