//! Destinations and folders.

use std::path::PathBuf;

use hf_core::api::{Destination as Engine, DestinationKind, Folder};
use serde::Serialize;
use tauri::State;

use super::CommandError;
use crate::state::AppState;

/// `Destination` of `types.ts`.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Destination {
    /// The identity, or "identity/folder id".
    pub id: String,
    /// `ownFolder`, `ownDevice` or `person`.
    pub kind: &'static str,
    /// The user's label, else the device's name.
    pub name: String,
    /// The folder's label, for a folder.
    pub folder: Option<String>,
    /// The platform (wire §3.3 key 4).
    pub platform: u64,
    /// Unix seconds.
    pub last_used: u64,
    /// The other side ended the relation.
    pub ended: bool,
}

impl From<Engine> for Destination {
    fn from(d: Engine) -> Self {
        Destination {
            id: d.id,
            kind: match d.kind {
                DestinationKind::OwnFolder => "ownFolder",
                DestinationKind::OwnDevice => "ownDevice",
                DestinationKind::Person => "person",
            },
            name: d.name,
            folder: d.folder,
            platform: d.platform,
            last_used: d.last_used,
            ended: d.ended,
        }
    }
}

impl AppState {
    /// Where files can go, newest use first.
    ///
    /// # Errors
    /// When the engine is not open.
    pub fn destinations(&self) -> Result<Vec<Destination>, CommandError> {
        let all = self.core()?.destinations();
        Ok(all.into_iter().map(Destination::from).collect())
    }

    /// # Errors
    /// Those of `Core::rename_destination`.
    pub async fn rename_destination(&self, id: &str, name: &str) -> Result<(), CommandError> {
        Ok(self.held().await?.rename_destination(id, name).await?)
    }

    /// # Errors
    /// Those of `Core::remove_destination`.
    pub async fn remove_destination(&self, id: &str) -> Result<(), CommandError> {
        Ok(self.held().await?.remove_destination(id).await?)
    }

    /// The folders of this device.
    ///
    /// # Errors
    /// When the engine is not open.
    pub fn folders(&self) -> Result<Vec<Folder>, CommandError> {
        Ok(self.core()?.folders())
    }

    /// # Errors
    /// Those of `Core::add_folder`.
    pub async fn add_folder(&self, path: PathBuf, label: &str) -> Result<Folder, CommandError> {
        Ok(self.held().await?.add_folder(path, label).await?)
    }

    /// # Errors
    /// Those of `Core::remove_folder`.
    pub async fn remove_folder(&self, id: &str) -> Result<(), CommandError> {
        Ok(self.held().await?.remove_folder(id).await?)
    }
}

/// [`AppState::destinations`].
///
/// # Errors
/// As there.
#[tauri::command]
pub async fn destinations(state: State<'_, AppState>) -> Result<Vec<Destination>, CommandError> {
    state.destinations()
}

/// [`AppState::rename_destination`].
///
/// # Errors
/// As there.
#[tauri::command]
pub async fn rename_destination(
    state: State<'_, AppState>,
    id: String,
    name: String,
) -> Result<(), CommandError> {
    state.rename_destination(&id, &name).await
}

/// [`AppState::remove_destination`].
///
/// # Errors
/// As there.
#[tauri::command]
pub async fn remove_destination(
    state: State<'_, AppState>,
    id: String,
) -> Result<(), CommandError> {
    state.remove_destination(&id).await
}

/// [`AppState::folders`].
///
/// # Errors
/// As there.
#[tauri::command]
pub async fn folders(state: State<'_, AppState>) -> Result<Vec<Folder>, CommandError> {
    state.folders()
}

/// [`AppState::add_folder`].
///
/// # Errors
/// As there.
#[tauri::command]
pub async fn add_folder(
    state: State<'_, AppState>,
    path: PathBuf,
    label: String,
) -> Result<Folder, CommandError> {
    state.add_folder(path, &label).await
}

/// [`AppState::remove_folder`].
///
/// # Errors
/// As there.
#[tauri::command]
pub async fn remove_folder(state: State<'_, AppState>, id: String) -> Result<(), CommandError> {
    state.remove_folder(&id).await
}
