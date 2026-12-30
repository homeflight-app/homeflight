//! Sending and the list of transfers.

use std::path::PathBuf;

use hf_core::api::{Event, FileSource, NoteInput};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::State;

use super::CommandError;
use crate::events::to_json;
use crate::state::AppState;

/// `Phrase` of `types.ts`.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Phrase {
    /// A key of `i18n/*.json`.
    pub key: String,
    /// Its values.
    pub params: Vec<(String, String)>,
}

/// `Forecast` of `types.ts`.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Forecast {
    /// It cannot be sent.
    pub blocked: bool,
    /// What will happen; the first is the main one.
    pub phrases: Vec<Phrase>,
}

/// `NoteInput` of `types.ts`. It has no `Debug`: its content goes to no log.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum NoteArg {
    /// An http or https URL.
    Link {
        /// The URL.
        url: String,
    },
    /// A text.
    Text {
        /// The text.
        text: String,
    },
}

impl From<NoteArg> for NoteInput {
    fn from(note: NoteArg) -> Self {
        match note {
            NoteArg::Link { url } => NoteInput::Link(url),
            NoteArg::Text { text } => NoteInput::Text(text),
        }
    }
}

impl AppState {
    /// What will happen to a send of `bytes` to `to`.
    ///
    /// # Errors
    /// Those of `Core::forecast`.
    pub async fn forecast(&self, to: &str, bytes: u64) -> Result<Forecast, CommandError> {
        let forecast = self.held().await?.forecast(to, bytes).await?;
        let phrases = forecast.phrases.into_iter().map(|p| Phrase {
            key: p.key,
            params: p.params,
        });
        Ok(Forecast {
            blocked: forecast.blocked,
            phrases: phrases.collect(),
        })
    }

    /// Sends the files at these paths and returns the transfer id.
    ///
    /// # Errors
    /// Those of `Core::send_files`.
    pub async fn send_files(&self, to: &str, files: Vec<PathBuf>) -> Result<String, CommandError> {
        let files = files.into_iter().map(FileSource::Path).collect();
        Ok(self.held().await?.send_files(to, files).await?)
    }

    /// Sends a link or a text and returns the transfer id.
    ///
    /// # Errors
    /// Those of `Core::send_note`.
    pub async fn send_note(&self, to: &str, note: NoteArg) -> Result<String, CommandError> {
        Ok(self.held().await?.send_note(to, note.into()).await?)
    }

    /// Sends and receives, newest first, as the `Transfer` of `types.ts`.
    ///
    /// # Errors
    /// When the engine is not open.
    pub fn transfers(&self) -> Result<Vec<Value>, CommandError> {
        let all = self.core()?.transfers().into_iter();
        // The same JSON the events carry.
        let json = all.map(|t| to_json(&Event::Transfer(t))["transfer"].take());
        Ok(json.collect())
    }

    /// # Errors
    /// Those of `Core::clear_history`.
    pub async fn clear_history(&self) -> Result<(), CommandError> {
        Ok(self.held().await?.clear_history().await?)
    }

    /// Answers a person's first send.
    ///
    /// # Errors
    /// Those of `Core::accept_first`.
    pub async fn accept_first(&self, id: &str, accept: bool) -> Result<(), CommandError> {
        Ok(self.held().await?.accept_first(id, accept).await?)
    }

    /// # Errors
    /// Those of `Core::cancel`.
    pub async fn cancel(&self, id: &str) -> Result<(), CommandError> {
        Ok(self.held().await?.cancel(id).await?)
    }

    /// # Errors
    /// Those of `Core::retry`.
    pub async fn retry(&self, id: &str) -> Result<String, CommandError> {
        Ok(self.held().await?.retry(id).await?)
    }
}

/// [`AppState::forecast`].
///
/// # Errors
/// As there.
#[tauri::command]
pub async fn forecast(
    state: State<'_, AppState>,
    to: String,
    bytes: u64,
) -> Result<Forecast, CommandError> {
    state.forecast(&to, bytes).await
}

/// [`AppState::send_files`].
///
/// # Errors
/// As there.
#[tauri::command]
pub async fn send_files(
    state: State<'_, AppState>,
    to: String,
    files: Vec<PathBuf>,
) -> Result<String, CommandError> {
    state.send_files(&to, files).await
}

/// [`AppState::send_note`].
///
/// # Errors
/// As there.
#[tauri::command]
pub async fn send_note(
    state: State<'_, AppState>,
    to: String,
    note: NoteArg,
) -> Result<String, CommandError> {
    state.send_note(&to, note).await
}

/// [`AppState::transfers`].
///
/// # Errors
/// As there.
#[tauri::command]
pub async fn transfers(state: State<'_, AppState>) -> Result<Vec<Value>, CommandError> {
    state.transfers()
}

/// [`AppState::clear_history`].
///
/// # Errors
/// As there.
#[tauri::command]
pub async fn clear_history(state: State<'_, AppState>) -> Result<(), CommandError> {
    state.clear_history().await
}

/// [`AppState::accept_first`].
///
/// # Errors
/// As there.
#[tauri::command]
pub async fn accept_first(
    state: State<'_, AppState>,
    id: String,
    accept: bool,
) -> Result<(), CommandError> {
    state.accept_first(&id, accept).await
}

/// [`AppState::cancel`].
///
/// # Errors
/// As there.
#[tauri::command]
pub async fn cancel(state: State<'_, AppState>, id: String) -> Result<(), CommandError> {
    state.cancel(&id).await
}

/// [`AppState::retry`].
///
/// # Errors
/// As there.
#[tauri::command]
pub async fn retry(state: State<'_, AppState>, id: String) -> Result<String, CommandError> {
    state.retry(&id).await
}
