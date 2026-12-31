//! Recording the screen: a screen or a window, with the computer's sound, a
//! microphone, and where the pointer was. While it runs Montague is out of
//! the way, and its item in the menu bar has Stop. What was recorded goes at
//! the end of the timeline.
//!
//! Only on a Mac so far.

pub mod clicks;
pub mod movie;
pub mod pointer;

#[cfg(target_os = "macos")]
mod capture;
#[cfg(target_os = "macos")]
mod recorder;

#[cfg(target_os = "macos")]
pub use recorder::*;

#[cfg(not(target_os = "macos"))]
pub use elsewhere::*;

/// How to record, as the UI asks.
#[derive(Clone, Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Options {
    /// Record a microphone: this one, or with none, the system's own.
    pub voice: bool,
    pub input: Option<String>,
    /// Record what the computer plays.
    pub sound: bool,
    /// Hide Montague meanwhile.
    pub hide: bool,
}

#[cfg(not(target_os = "macos"))]
mod elsewhere {
    use tauri::AppHandle;

    const ONLY_ON_A_MAC: &str = "recording the screen only works on a Mac so far";

    #[derive(Default)]
    pub struct Recorder {}

    #[tauri::command]
    pub fn screen_recordable() -> bool {
        false
    }

    #[tauri::command]
    pub fn screen_record(_options: super::Options) -> Result<bool, String> {
        Err(ONLY_ON_A_MAC.into())
    }

    #[tauri::command]
    pub fn screen_cancel() {}

    #[tauri::command]
    pub fn screen_stop(_app: AppHandle) {}

    pub fn discard(_: &AppHandle) {}

    pub fn quitting(_: &AppHandle) {}
}
