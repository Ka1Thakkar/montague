//! Transcripts of media files, made on this machine with whisper.cpp.
//!
//! Times are the media file's own (seconds from its first video frame, as
//! the preview counts it), so a transcript stays right however the file is
//! cut up on the timeline. Each one is worked out once, in the background,
//! and kept on disk next to the proxies.

use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::os::raw::c_int;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use whisper_rs::{DtwMode, DtwModelPreset, FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

use super::loudness::RATE;
use crate::preview::audio::AudioDecoder;
use crate::preview::decode;

/// A spoken word, seconds of media time.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Word {
    pub start: f64,
    pub end: f64,
    /// As said, with any punctuation after it.
    pub text: String,
    /// How sure the model was, 0 to 1.
    pub p: f32,
}

/// A stretch of speech, about a sentence.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Segment {
    pub start: f64,
    pub end: f64,
    pub text: String,
    pub words: Vec<Word>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Transcript {
    /// The language heard, as a code like "en".
    pub language: String,
    /// The model that made it.
    pub model: String,
    pub segments: Vec<Segment>,
}

/// Where a phrase is said.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Match {
    pub start: f64,
    pub end: f64,
    /// The words matched, as said.
    pub text: String,
    /// The segment they are in.
    pub context: String,
}

/// Lowercase letters and digits only, for matching words however they are
/// written or punctuated.
pub fn normalise(word: &str) -> String {
    word.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

impl Transcript {
    pub fn words(&self) -> impl Iterator<Item = &Word> {
        self.segments.iter().flat_map(|s| s.words.iter())
    }

    /// Segments that overlap `start..end`.
    pub fn between(&self, start: f64, end: f64) -> impl Iterator<Item = &Segment> {
        self.segments.iter().filter(move |s| s.end > start && s.start < end)
    }

    /// Every place `phrase` is said, as whole words, ignoring case and
    /// punctuation.
    pub fn search(&self, phrase: &str) -> Vec<Match> {
        self.find(phrase, false)
    }

    /// As [`Transcript::search`], for a phrase still being typed: its last
    /// word may be only the start of one.
    pub fn search_typed(&self, phrase: &str) -> Vec<Match> {
        self.find(phrase, true)
    }

    fn find(&self, phrase: &str, typing: bool) -> Vec<Match> {
        let wanted: Vec<String> = phrase.split_whitespace().map(normalise).filter(|w| !w.is_empty()).collect();
        if wanted.is_empty() {
            return Vec::new();
        }
        let words: Vec<(&Segment, &Word, String)> =
            self.segments.iter().flat_map(|s| s.words.iter().map(move |w| (s, w, normalise(&w.text)))).filter(|(.., n)| !n.is_empty()).collect();
        let mut found = Vec::new();
        for i in 0..words.len().saturating_sub(wanted.len() - 1) {
            let said = |j: usize| {
                let n = &words[i + j].2;
                n == &wanted[j] || (typing && j + 1 == wanted.len() && n.starts_with(&wanted[j]))
            };
            if (0..wanted.len()).all(said) {
                let run = &words[i..i + wanted.len()];
                found.push(Match {
                    start: run[0].1.start,
                    end: run[run.len() - 1].1.end,
                    text: run.iter().map(|(_, w, _)| w.text.trim()).collect::<Vec<_>>().join(" "),
                    context: run[0].0.text.trim().to_string(),
                });
            }
        }
        found
    }
}

/// `path`'s sound as 16 kHz mono from media time 0, or `None` if it has none.
fn samples(path: &Path) -> Result<Option<Vec<f32>>, String> {
    decode::init().map_err(|e| e.to_string())?;
    let Some((mut decoder, _)) = AudioDecoder::open_aligned(path, RATE, 1).map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    let mut all = Vec::new();
    while decoder.read(&mut all).map_err(|e| e.to_string())? {}
    Ok(Some(all))
}

/// What the whisper.cpp callbacks see, for as long as one run lasts.
struct Hooks<'a> {
    progress: &'a mut dyn FnMut(f64),
    cancel: &'a AtomicBool,
}

unsafe extern "C" fn on_progress(_: *mut whisper_rs::WhisperSysContext, _: *mut whisper_rs::WhisperSysState, percent: c_int, data: *mut c_void) {
    // SAFETY: `data` is the `Hooks` that `run` keeps alive across `full`.
    let hooks = unsafe { &mut *(data as *mut Hooks<'_>) };
    (hooks.progress)(f64::from(percent) / 100.0);
}

unsafe extern "C" fn should_abort(data: *mut c_void) -> bool {
    // SAFETY: as for `on_progress`.
    let hooks = unsafe { &*(data as *const Hooks<'_>) };
    hooks.cancel.load(Ordering::Acquire)
}

/// A loaded model.
pub struct Model {
    name: String,
    context: WhisperContext,
}

impl Model {
    pub fn load(name: &str, file: &Path) -> Result<Model, String> {
        quiet();
        let mut params = WhisperContextParameters::default();
        // Word times from the model's attention (DTW), which follow the
        // speech far better than whisper's own timestamp tokens.
        if let Some(model_preset) = dtw_preset(file) {
            params.dtw_parameters.mode = DtwMode::ModelPreset { model_preset };
        }
        let context = WhisperContext::new_with_params(file, params)
            .map_err(|e| format!("couldn't load the speech model: {e}"))?;
        Ok(Model { name: name.into(), context })
    }

    /// Transcribes `path`. `None` when it has no sound or `cancel` was set.
    pub fn transcribe(&self, path: &Path, progress: &mut dyn FnMut(f64), cancel: &AtomicBool) -> Result<Option<Transcript>, String> {
        let Some(audio) = samples(path)? else { return Ok(None) };
        if cancel.load(Ordering::Acquire) {
            return Ok(None);
        }
        let mut state = self.context.create_state().map_err(|e| e.to_string())?;
        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        params.set_language(Some("auto"));
        params.set_token_timestamps(true);
        params.set_print_special(false);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, 8);
        params.set_n_threads(threads as c_int);
        let mut hooks = Hooks { progress, cancel };
        let data = &mut hooks as *mut Hooks<'_> as *mut c_void;
        // SAFETY: the callbacks only run inside `full` below, while `hooks`
        // is alive and not otherwise used.
        unsafe {
            params.set_progress_callback(Some(on_progress));
            params.set_progress_callback_user_data(data);
            params.set_abort_callback(Some(should_abort));
            params.set_abort_callback_user_data(data);
        }
        let result = state.full(params, &audio);
        if cancel.load(Ordering::Acquire) {
            return Ok(None);
        }
        result.map_err(|e| format!("transcription failed: {e}"))?;

        let eot = self.context.token_eot();
        let language = whisper_rs::get_lang_str(state.full_lang_id_from_state()).unwrap_or("").to_string();
        // Words as whisper hears them: where each starts, from DTW where it
        // ran (or whisper's own timestamps), and which segment it's in.
        let mut raw: Vec<RawWord> = Vec::new();
        let mut texts = Vec::new();
        for segment in state.as_iter() {
            let index = texts.len();
            let first = raw.len();
            for i in 0..segment.n_tokens() {
                let Some(token) = segment.get_token(i) else { continue };
                // Timestamps, language and the rest of whisper's own tokens.
                if token.token_id() >= eot {
                    continue;
                }
                let Ok(bytes) = token.to_bytes() else { continue };
                let data = token.token_data();
                let at = if data.t_dtw >= 0 { data.t_dtw } else { data.t0 } as f64 / 100.0;
                let continues = raw.len() > first && !bytes.starts_with(b" ");
                match raw.last_mut() {
                    // Tokens without a leading space continue the word.
                    Some(word) if continues => {
                        word.text.extend_from_slice(bytes);
                        word.p += data.p;
                        word.tokens += 1;
                    }
                    _ => raw.push(RawWord { text: bytes.to_vec(), start: at, p: data.p, tokens: 1, segment: index }),
                }
            }
            texts.push(String::from_utf8_lossy(segment.to_bytes().unwrap_or_default()).trim().to_string());
        }
        raw.retain(|w| !String::from_utf8_lossy(&w.text).trim().is_empty());
        let words = place(&raw, &Levels::of(&audio));

        let mut segments: Vec<Segment> = texts.into_iter().map(|text| Segment { start: 0.0, end: 0.0, text, words: Vec::new() }).collect();
        for (w, word) in raw.iter().zip(words) {
            segments[w.segment].words.push(word);
        }
        segments.retain(|s| !s.words.is_empty());
        for s in &mut segments {
            s.start = s.words[0].start;
            s.end = s.words[s.words.len() - 1].end;
        }
        Ok(Some(Transcript { language, model: self.name.clone(), segments }))
    }
}

/// The DTW alignment heads for a standard model, from its file name
/// (`ggml-base.bin`, `ggml-large-v3-turbo-q5_0.bin` and so on).
fn dtw_preset(file: &Path) -> Option<DtwModelPreset> {
    let name = file.file_stem()?.to_str()?.strip_prefix("ggml-")?;
    // Quantised files keep their model's heads.
    let name = name.split_once("-q").map_or(name, |(m, _)| m);
    Some(match name {
        "tiny" => DtwModelPreset::Tiny,
        "tiny.en" => DtwModelPreset::TinyEn,
        "base" => DtwModelPreset::Base,
        "base.en" => DtwModelPreset::BaseEn,
        "small" => DtwModelPreset::Small,
        "small.en" => DtwModelPreset::SmallEn,
        "medium" => DtwModelPreset::Medium,
        "medium.en" => DtwModelPreset::MediumEn,
        "large-v1" => DtwModelPreset::LargeV1,
        "large-v2" => DtwModelPreset::LargeV2,
        "large-v3" => DtwModelPreset::LargeV3,
        "large-v3-turbo" => DtwModelPreset::LargeV3Turbo,
        _ => return None,
    })
}

struct RawWord {
    text: Vec<u8>,
    start: f64,
    p: f32,
    tokens: usize,
    segment: usize,
}

/// Loudness of the sound in [`LEVEL_SECS`] windows, for finding where words
/// start and stop.
struct Levels(Vec<f32>);

const LEVEL_SECS: f64 = 0.01;
/// Quieter than this, dBFS, is a pause between words.
const PAUSE_DB: f32 = -45.0;
/// A pause is at least this long.
const PAUSE_SECS: f64 = 0.12;
/// No word is placed longer than this.
const LONGEST_WORD: f64 = 1.5;

impl Levels {
    fn of(samples: &[f32]) -> Levels {
        let window = (LEVEL_SECS * f64::from(RATE)) as usize;
        Levels(
            samples
                .chunks(window)
                .map(|w| {
                    let mean = w.iter().map(|s| s * s).sum::<f32>() / w.len() as f32;
                    10.0 * mean.max(1e-12).log10()
                })
                .collect(),
        )
    }

    fn duration(&self) -> f64 {
        self.0.len() as f64 * LEVEL_SECS
    }

    fn index(&self, t: f64) -> usize {
        ((t / LEVEL_SECS).floor().max(0.0) as usize).min(self.0.len())
    }

    fn loud(&self, i: usize) -> bool {
        self.0.get(i).is_some_and(|db| *db >= PAUSE_DB)
    }

    /// Where the sound that's going on at `t` (or starts soonest after it,
    /// before `limit`) next pauses, or `limit`.
    fn stops_after(&self, t: f64, limit: f64) -> f64 {
        let (mut i, end) = (self.index(t), self.index(limit));
        while i < end && !self.loud(i) {
            i += 1;
        }
        let run = (PAUSE_SECS / LEVEL_SECS) as usize;
        while i < end {
            if (i..(i + run).min(end)).all(|j| !self.loud(j)) && i + run <= end {
                return i as f64 * LEVEL_SECS;
            }
            i += 1;
        }
        limit
    }

    /// Where the sound going on at `t` started, no earlier than `floor`.
    fn starts_before(&self, t: f64, floor: f64) -> f64 {
        let (mut i, low) = (self.index(t), self.index(floor));
        if !self.loud(i) {
            return t;
        }
        while i > low && self.loud(i - 1) {
            i -= 1;
        }
        i as f64 * LEVEL_SECS
    }
}

/// Each word's span: from where whisper places its start to where the sound
/// pauses or the next word starts. After a pause, a start is moved back to
/// where the sound begins, since the alignment tends to lag.
fn place(raw: &[RawWord], levels: &Levels) -> Vec<Word> {
    let mut starts: Vec<f64> = raw.iter().map(|w| w.start.clamp(0.0, levels.duration())).collect();
    for i in 1..starts.len() {
        starts[i] = starts[i].max(starts[i - 1]);
    }
    let mut words = Vec::with_capacity(raw.len());
    let mut previous_end = 0.0;
    for (i, w) in raw.iter().enumerate() {
        let mut start = starts[i];
        if i == 0 || previous_end < start {
            start = levels.starts_before(start, f64::max(previous_end, start - 0.3));
        }
        let limit = starts.get(i + 1).copied().unwrap_or(f64::INFINITY).min(start + LONGEST_WORD).min(levels.duration());
        let end = levels.stops_after(start, limit).max(start);
        previous_end = end;
        words.push(Word {
            start: round(start),
            end: round(end),
            text: String::from_utf8_lossy(&w.text).trim().to_string(),
            p: w.p / w.tokens as f32,
        });
    }
    words
}

fn round(secs: f64) -> f64 {
    (secs * 1000.0).round() / 1000.0
}

/// Keeps whisper.cpp from writing to the terminal.
fn quiet() {
    whisper_rs::install_logging_hooks();
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum Status {
    Queued,
    Working { fraction: f64 },
    Ready,
    /// The file has no sound.
    NoSound,
    /// There's no speech model to transcribe with yet.
    NeedsModel,
    Failed { error: String },
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub media: PathBuf,
    #[serde(flatten)]
    pub status: Status,
}

struct State {
    status: HashMap<PathBuf, Status>,
    ready: HashMap<PathBuf, Arc<Transcript>>,
    /// Each file's [`super::cache_key`] when it was asked for; a file whose
    /// key has changed since was edited, and its status and transcript are
    /// out of date.
    stamps: HashMap<PathBuf, String>,
    queue: VecDeque<PathBuf>,
    /// The model to use: its name and file.
    model: Option<(String, PathBuf)>,
    stopped: bool,
}

/// Transcribes media files one at a time in the background, keeping the
/// results in memory and in `dir`.
pub struct Transcripts {
    dir: PathBuf,
    state: Mutex<State>,
    wake: Condvar,
    /// Notified on every status change, for [`Transcripts::wait`].
    changed: Condvar,
    cancel: AtomicBool,
    on_event: Box<dyn Fn(Event) + Send + Sync>,
}

impl Transcripts {
    pub fn start(dir: PathBuf, on_event: impl Fn(Event) + Send + Sync + 'static) -> Arc<Transcripts> {
        let transcripts = Arc::new(Transcripts {
            dir,
            state: Mutex::new(State { status: HashMap::new(), ready: HashMap::new(), stamps: HashMap::new(), queue: VecDeque::new(), model: None, stopped: false }),
            wake: Condvar::new(),
            changed: Condvar::new(),
            cancel: AtomicBool::new(false),
            on_event: Box::new(on_event),
        });
        let worker = transcripts.clone();
        std::thread::Builder::new()
            .name("montague-transcripts".into())
            .spawn(move || worker.run())
            .expect("spawn the transcript worker");
        transcripts
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set(&self, media: &Path, status: Status) {
        self.lock().status.insert(media.to_path_buf(), status.clone());
        self.changed.notify_all();
        (self.on_event)(Event { media: media.to_path_buf(), status });
    }

    /// Uses `model` (a name and its file) from now on: starts on the files
    /// that were waiting for one, and does the finished and failed ones
    /// again with it. Their old transcripts stay readable meanwhile.
    pub fn set_model(&self, model: Option<(String, PathBuf)>) {
        let waiting: Vec<PathBuf> = {
            let mut state = self.lock();
            if state.model == model {
                return;
            }
            state.model = model;
            if state.model.is_none() {
                return;
            }
            state
                .status
                .iter()
                .filter(|(_, s)| matches!(s, Status::NeedsModel | Status::Ready | Status::Failed { .. }))
                .map(|(p, _)| p.clone())
                .collect()
        };
        for media in waiting {
            self.lock().status.remove(&media);
            self.request(&media);
        }
    }

    pub fn model(&self) -> Option<String> {
        self.lock().model.as_ref().map(|(name, _)| name.clone())
    }

    /// Queues `media` unless it is done, queued or underway.
    pub fn request(&self, media: &Path) {
        let stamp = super::cache_key(media);
        let mut state = self.lock();
        if state.stamps.get(media) != stamp.as_ref() {
            state.status.remove(media);
            state.ready.remove(media);
            match stamp {
                Some(stamp) => state.stamps.insert(media.to_path_buf(), stamp),
                None => state.stamps.remove(media),
            };
        }
        let status = match state.status.get(media) {
            Some(Status::Failed { .. }) | None if state.model.is_none() => Status::NeedsModel,
            Some(Status::Failed { .. }) | None => Status::Queued,
            Some(_) => return,
        };
        state.status.insert(media.to_path_buf(), status.clone());
        if status == Status::Queued {
            state.queue.push_back(media.to_path_buf());
        }
        drop(state);
        self.wake.notify_one();
        self.changed.notify_all();
        (self.on_event)(Event { media: media.to_path_buf(), status });
    }

    /// `media`'s transcript, unless the file has changed since.
    pub fn get(&self, media: &Path) -> Option<Arc<Transcript>> {
        let stamp = super::cache_key(media);
        let state = self.lock();
        (state.stamps.get(media) == stamp.as_ref()).then(|| state.ready.get(media).cloned()).flatten()
    }

    /// Where `media` has got to; `None` if it was never asked for or has
    /// changed since, so [`Transcripts::request`] it.
    pub fn status(&self, media: &Path) -> Option<Status> {
        let stamp = super::cache_key(media);
        let state = self.lock();
        (state.stamps.get(media) == stamp.as_ref()).then(|| state.status.get(media).cloned()).flatten()
    }

    /// Waits up to `timeout` for `media` to be done (or to fail, or to need a
    /// model), and says where it got to.
    pub fn wait(&self, media: &Path, timeout: Duration) -> Option<Status> {
        let deadline = Instant::now() + timeout;
        let mut state = self.lock();
        loop {
            let status = state.status.get(media).cloned();
            match status {
                Some(Status::Queued | Status::Working { .. }) if !state.stopped => {}
                other => return other,
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return status;
            }
            state = self.changed.wait_timeout(state, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    pub fn statuses(&self) -> Vec<Event> {
        self.lock().status.iter().map(|(media, status)| Event { media: media.clone(), status: status.clone() }).collect()
    }

    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Release);
        self.lock().stopped = true;
        self.wake.notify_all();
        self.changed.notify_all();
    }

    fn run(&self) {
        let mut loaded: Option<(PathBuf, Arc<Model>)> = None;
        loop {
            let (media, model) = {
                let mut state = self.lock();
                loop {
                    if state.stopped {
                        return;
                    }
                    if let Some(next) = state.queue.pop_front() {
                        break (next, state.model.clone());
                    }
                    state = self.wake.wait(state).unwrap_or_else(|e| e.into_inner());
                }
            };
            let Some((name, file)) = model else {
                self.set(&media, Status::NeedsModel);
                continue;
            };
            let result = self.cached(&media, &name).map(Ok).unwrap_or_else(|| {
                let model = match &loaded {
                    Some((f, m)) if *f == file => m.clone(),
                    _ => {
                        self.set(&media, Status::Working { fraction: 0.0 });
                        let m = Arc::new(Model::load(&name, &file)?);
                        loaded = Some((file.clone(), m.clone()));
                        m
                    }
                };
                self.make(&media, &model)
            });
            if self.lock().stopped {
                return;
            }
            let status = match result {
                Ok(Some(transcript)) => {
                    self.lock().ready.insert(media.clone(), transcript);
                    Status::Ready
                }
                Ok(None) => Status::NoSound,
                Err(error) => Status::Failed { error },
            };
            self.set(&media, status);
        }
    }

    fn cache_file(&self, media: &Path, model: &str) -> Option<PathBuf> {
        Some(self.dir.join(format!("{}.{model}.json", super::cache_key(media)?)))
    }

    fn cached(&self, media: &Path, model: &str) -> Option<Option<Arc<Transcript>>> {
        let bytes = std::fs::read(self.cache_file(media, model)?).ok()?;
        serde_json::from_slice::<Option<Transcript>>(&bytes).ok().map(|t| t.map(Arc::new))
    }

    fn make(&self, media: &Path, model: &Model) -> Result<Option<Arc<Transcript>>, String> {
        self.set(media, Status::Working { fraction: 0.0 });
        let mut reported = 0.0;
        let transcript = model.transcribe(
            media,
            &mut |fraction| {
                if fraction - reported >= 0.02 {
                    reported = fraction;
                    self.set(media, Status::Working { fraction });
                }
            },
            &self.cancel,
        )?;
        if self.cancel.load(Ordering::Acquire) {
            return Err("stopped".into());
        }
        // Kept for next time; a failure to write only costs that.
        if let Some(file) = self.cache_file(media, &model.name) {
            let _ = std::fs::create_dir_all(&self.dir);
            if let Ok(json) = serde_json::to_vec(&transcript) {
                let partial = file.with_extension("json.part");
                if std::fs::write(&partial, json).is_ok() {
                    let _ = std::fs::rename(&partial, &file);
                }
            }
        }
        Ok(transcript.map(Arc::new))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(start: f64, text: &str) -> Word {
        Word { start, end: start + 0.3, text: text.into(), p: 0.9 }
    }

    #[test]
    fn search_matches_whole_words_ignoring_case_and_punctuation() {
        let transcript = Transcript {
            language: "en".into(),
            model: "test".into(),
            segments: vec![
                Segment { start: 0.0, end: 1.0, text: "So, um, hello there.".into(), words: vec![word(0.0, "So,"), word(0.3, "um,"), word(0.6, "hello"), word(0.9, "there.")] },
                Segment { start: 2.0, end: 3.0, text: "Hello there!".into(), words: vec![word(2.0, "Hello"), word(2.3, "there!")] },
            ],
        };
        let found = transcript.search("hello, THERE");
        assert_eq!(found.len(), 2);
        assert_eq!((found[0].start, found[0].end, found[0].text.as_str()), (0.6, 1.2, "hello there."));
        assert_eq!(found[1].context, "Hello there!");
        assert_eq!(transcript.search("um").len(), 1);
        assert!(transcript.search("the").is_empty(), "only whole words match");
        assert!(transcript.search("there so").is_empty());
        assert!(transcript.search(" ,. ").is_empty());

        // Still being typed: the last word may go on, the others may not.
        assert_eq!(transcript.search_typed("hello th").len(), 2);
        assert_eq!(transcript.search_typed("hello th")[1].text, "Hello there!");
        assert!(transcript.search_typed("hel there").is_empty());
    }
}
