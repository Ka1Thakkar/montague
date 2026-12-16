//! Speech models for transcription: which ones Montague offers, where they
//! live, and fetching them. They are whisper.cpp's GGML files, downloaded
//! from its Hugging Face repository with the system's `curl`.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// A model Montague can download.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Model {
    /// Short name, also the file's middle part.
    pub name: &'static str,
    pub label: &'static str,
    /// The file's size, to show progress and check the download.
    pub bytes: u64,
    pub note: &'static str,
}

/// Smallest to best. All speak many languages and detect which one is used.
pub const MODELS: &[Model] = &[
    Model { name: "base", label: "Base", bytes: 147_951_465, note: "Quick, good for clear speech" },
    Model { name: "small", label: "Small", bytes: 487_601_967, note: "Slower, more accurate" },
    Model { name: "large-v3-turbo-q5_0", label: "Large Turbo", bytes: 574_041_195, note: "Most accurate; best with a GPU" },
];

pub fn find(name: &str) -> Option<Model> {
    MODELS.iter().copied().find(|m| m.name == name)
}

impl Model {
    pub fn file(&self, dir: &Path) -> PathBuf {
        dir.join(format!("ggml-{}.bin", self.name))
    }

    pub fn url(&self) -> String {
        format!("https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-{}.bin", self.name)
    }

    pub fn installed(&self, dir: &Path) -> bool {
        self.file(dir).is_file()
    }
}

/// The best model already downloaded to `dir`.
pub fn best_installed(dir: &Path) -> Option<(Model, PathBuf)> {
    MODELS.iter().rev().find(|m| m.installed(dir)).map(|m| (*m, m.file(dir)))
}

/// Downloads `model` into `dir`. `progress` gets the fraction done now and
/// then; `cancel` stops it. Leaves nothing behind unless it finishes.
pub fn download(model: Model, dir: &Path, progress: &mut dyn FnMut(f64), cancel: &AtomicBool) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let out = model.file(dir);
    let partial = out.with_extension("bin.part");
    let mut child = Command::new("curl")
        .args(["--location", "--fail", "--silent", "--show-error", "--output"])
        .arg(&partial)
        .arg(model.url())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("couldn't run curl: {e}"))?;
    let expected = model.bytes as f64;
    let status = loop {
        if cancel.load(Ordering::Acquire) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_file(&partial);
            return Err("cancelled".into());
        }
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        let got = std::fs::metadata(&partial).map(|m| m.len() as f64).unwrap_or(0.0);
        progress((got / expected).min(0.99));
        std::thread::sleep(Duration::from_millis(250));
    };
    if !status.success() {
        let mut error = String::new();
        if let Some(mut stderr) = child.stderr.take() {
            use std::io::Read;
            let _ = stderr.read_to_string(&mut error);
        }
        let _ = std::fs::remove_file(&partial);
        let error = error.trim();
        return Err(if error.is_empty() { format!("download failed ({status})") } else { error.to_string() });
    }
    // A missing file is an HTTP error, which `--fail` catches; a cut-off or
    // changed one is caught here.
    let got = std::fs::metadata(&partial).map(|m| m.len()).unwrap_or(0);
    if got != model.bytes {
        let _ = std::fs::remove_file(&partial);
        return Err(format!("the download came to {got} bytes, not {}", model.bytes));
    }
    std::fs::rename(&partial, &out).map_err(|e| e.to_string())?;
    progress(1.0);
    Ok(out)
}
