//! Transcription in the app: the background worker that transcribes the
//! project's media, the speech models the user can download, and which one
//! is in use. Media with sound is transcribed as it arrives once a model is
//! installed; transcripts are cached on disk per file and model.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use tauri::{AppHandle, Emitter, Manager, State};

use crate::index::models::{self, MODELS};
use crate::index::transcript::{self, Transcripts};
use crate::project::Project;

pub struct Speech {
    pub transcripts: Arc<Transcripts>,
    models_dir: PathBuf,
    /// Remembers the chosen model across launches.
    choice_file: PathBuf,
    /// The model being downloaded, and its cancel flag.
    download: Mutex<Option<(String, Arc<AtomicBool>)>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ModelInfo {
    #[serde(flatten)]
    model: models::Model,
    installed: bool,
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeechModels {
    models: Vec<ModelInfo>,
    /// The model transcribing now.
    current: Option<String>,
    downloading: Option<String>,
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct DownloadProgress {
    name: String,
    fraction: f64,
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct DownloadDone {
    name: String,
    error: Option<String>,
}

impl Speech {
    /// Transcribes with `name` from now on, if it's installed.
    fn use_model(&self, name: &str) -> Result<(), String> {
        let model = models::find(name).ok_or_else(|| format!("no speech model called {name}"))?;
        if !model.installed(&self.models_dir) {
            return Err(format!("the {} model isn't downloaded", model.label));
        }
        self.transcripts.set_model(Some((model.name.to_string(), model.file(&self.models_dir))));
        // Only costs remembering it next launch.
        let _ = std::fs::write(&self.choice_file, model.name);
        Ok(())
    }

    fn models(&self) -> SpeechModels {
        SpeechModels {
            models: MODELS.iter().map(|m| ModelInfo { model: *m, installed: m.installed(&self.models_dir) }).collect(),
            current: self.transcripts.model(),
            downloading: lock(&self.download).as_ref().map(|(name, _)| name.clone()),
        }
    }

    /// Queues the project's media with sound for transcription.
    pub fn request_project(&self, project: &Project) {
        for media in project.media.values().filter(|m| m.has_audio) {
            self.transcripts.request(&media.path);
        }
    }
}

pub fn setup(app: &AppHandle) -> Result<(), String> {
    let cache = app.path().app_cache_dir().map_err(|e| e.to_string())?.join("transcripts");
    let data = app.path().app_data_dir().map_err(|e| e.to_string())?;
    let models_dir = data.join("speech-models");
    let events = app.clone();
    let transcripts = Transcripts::start(cache, move |event| {
        let _ = events.emit("transcript://status", event);
    });
    let speech = Speech { transcripts, models_dir, choice_file: data.join("speech-model"), download: Mutex::new(None) };

    // The model chosen last time, or else the best one downloaded.
    let chosen = std::fs::read_to_string(&speech.choice_file).ok();
    let used = chosen.is_some_and(|name| speech.use_model(name.trim()).is_ok());
    if !used && let Some((model, file)) = models::best_installed(&speech.models_dir) {
        speech.transcripts.set_model(Some((model.name.to_string(), file)));
    }
    app.manage(speech);
    Ok(())
}

/// Every media file's transcript status, for the UI when it starts.
#[tauri::command]
pub fn transcript_statuses(speech: State<'_, Speech>) -> Vec<transcript::Event> {
    speech.transcripts.statuses()
}

/// A media file's transcript, if it's ready.
#[tauri::command]
pub fn transcript_get(speech: State<'_, Speech>, media: PathBuf) -> Option<transcript::Transcript> {
    speech.transcripts.get(&media).map(|t| (*t).clone())
}

#[derive(serde::Serialize)]
pub struct Said {
    media: PathBuf,
    #[serde(flatten)]
    found: transcript::Match,
}

/// A file to search, and the parts of it that are in the cut, in seconds.
#[derive(serde::Deserialize)]
pub struct Searched {
    path: PathBuf,
    used: Vec<(f64, f64)>,
}

/// Where a phrase being typed is said in these files, those with transcripts:
/// at most `limit` places, those in the cut first.
#[tauri::command]
pub async fn transcript_search(speech: State<'_, Speech>, phrase: String, media: Vec<Searched>, limit: usize) -> Result<Vec<Said>, String> {
    let (mut said, mut unused) = (Vec::new(), Vec::new());
    for Searched { path, used } in media {
        let found = speech.transcripts.get(&path).map(|t| t.search_typed(&phrase)).unwrap_or_default();
        for found in found {
            let in_cut = used.iter().any(|&(from, to)| (from..to).contains(&found.start));
            (if in_cut { &mut said } else { &mut unused }).push(Said { media: path.clone(), found });
        }
    }
    said.append(&mut unused);
    said.truncate(limit);
    Ok(said)
}

#[tauri::command]
pub fn speech_models(speech: State<'_, Speech>) -> SpeechModels {
    speech.models()
}

#[tauri::command]
pub fn speech_model_use(speech: State<'_, Speech>, name: String) -> Result<SpeechModels, String> {
    speech.use_model(&name)?;
    Ok(speech.models())
}

/// Downloads a model in the background: `speech-model://progress` while it
/// runs, then `speech-model://done`. When it arrives, it's used.
#[tauri::command]
pub fn speech_model_download(app: AppHandle, speech: State<'_, Speech>, name: String) -> Result<SpeechModels, String> {
    let model = models::find(&name).ok_or_else(|| format!("no speech model called {name}"))?;
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut download = lock(&speech.download);
        if let Some((busy, _)) = download.as_ref() {
            return Err(format!("already downloading {busy}"));
        }
        *download = Some((model.name.to_string(), cancel.clone()));
    }
    let dir = speech.models_dir.clone();
    let worker = app.clone();
    std::thread::Builder::new()
        .name("montague-model-download".into())
        .spawn(move || {
            let name = model.name.to_string();
            let mut last = -1.0;
            let result = models::download(
                model,
                &dir,
                &mut |fraction| {
                    if fraction - last >= 0.01 || fraction >= 1.0 {
                        last = fraction;
                        let _ = worker.emit("speech-model://progress", DownloadProgress { name: name.clone(), fraction });
                    }
                },
                &cancel,
            );
            let speech = worker.state::<Speech>();
            *lock(&speech.download) = None;
            let error = result.err().or_else(|| speech.use_model(&name).err());
            let _ = worker.emit("speech-model://done", DownloadDone { name, error });
        })
        .map_err(|e| e.to_string())?;
    Ok(speech.models())
}

#[tauri::command]
pub fn speech_model_cancel(speech: State<'_, Speech>) {
    if let Some((_, cancel)) = lock(&speech.download).as_ref() {
        cancel.store(true, Ordering::Release);
    }
}
