//! The settings and the diagnostics.

use std::sync::atomic::Ordering;

use hf_core::api::Settings as Engine;
use serde::{Deserialize, Serialize};
use tauri::State;

use super::CommandError;
use crate::state::AppState;

/// `Settings` of `types.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(clippy::struct_excessive_bools)] // independent on/off switches
pub struct Settings {
    /// Whether finished transfers stay in the list.
    pub keep_history: bool,
    /// Whether the guardian runs.
    pub guardian: bool,
    /// Whether received links open by themselves.
    pub open_links: bool,
    /// Whether received texts are copied by themselves.
    pub copy_texts: bool,
    /// Whether received files open by themselves.
    pub open_files: bool,
}

/// `Diagnostics` of `types.ts`.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Diagnostics {
    /// Bytes on a direct path.
    pub direct_bytes: u64,
    /// Bytes through a relay.
    pub relay_bytes: u64,
    /// Connected to the relay now; `None` while the engine waits for the first device, registered but
    /// with no connection.
    pub relay_connected: Option<bool>,
    /// The engine's version.
    pub version: String,
}

impl AppState {
    /// The user's choices.
    ///
    /// # Errors
    /// When the engine is not open.
    pub fn settings(&self) -> Result<Settings, CommandError> {
        let s = self.core()?.settings();
        Ok(Settings {
            keep_history: s.keep_history,
            guardian: s.guardian,
            open_links: s.open_links,
            copy_texts: s.copy_texts,
            open_files: s.open_files,
        })
    }

    /// # Errors
    /// Those of `Core::set_settings`.
    pub async fn set_settings(&self, s: Settings) -> Result<(), CommandError> {
        let settings = Engine {
            keep_history: s.keep_history,
            guardian: s.guardian,
            open_links: s.open_links,
            copy_texts: s.copy_texts,
            open_files: s.open_files,
        };
        Ok(self.held().await?.set_settings(settings).await?)
    }

    /// "Open the files I send myself" is gone from Settings: who had it on has it off.
    pub async fn retire_open_files(&self) {
        let Ok(mut settings) = self.settings() else {
            return;
        };
        if settings.open_files {
            settings.open_files = false;
            // It is tried again on the next start.
            let _ = self.set_settings(settings).await;
        }
    }

    /// The counters and the state of the connection.
    ///
    /// # Errors
    /// When the engine is not open.
    pub fn diagnostics(&self) -> Result<Diagnostics, CommandError> {
        let core = self.core()?;
        let waits = self.quiet.load(Ordering::SeqCst) && core.device().relay_url.is_some();
        let d = core.diagnostics();
        Ok(Diagnostics {
            direct_bytes: d.direct_bytes,
            relay_bytes: d.relay_bytes,
            relay_connected: (!waits).then_some(d.relay_connected),
            version: d.version,
        })
    }
}

/// [`AppState::settings`].
///
/// # Errors
/// As there.
#[tauri::command]
pub async fn settings(state: State<'_, AppState>) -> Result<Settings, CommandError> {
    state.settings()
}

/// [`AppState::set_settings`].
///
/// # Errors
/// As there.
#[tauri::command]
pub async fn set_settings(
    state: State<'_, AppState>,
    settings: Settings,
) -> Result<(), CommandError> {
    state.set_settings(settings).await
}

/// [`AppState::diagnostics`].
///
/// # Errors
/// As there.
#[tauri::command]
pub async fn diagnostics(state: State<'_, AppState>) -> Result<Diagnostics, CommandError> {
    state.diagnostics()
}
