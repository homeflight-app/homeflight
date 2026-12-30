//! The system's file pickers, opening the folder of something received or sent, and the pictures of
//! the list. Every path is read from the engine's record of an id; none comes from the page.

use std::fs;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use hf_core::api::Direction;
use tauri::{AppHandle, Manager, WebviewWindow};
use tauri_plugin_dialog::{DialogExt, FilePath};
use tauri_plugin_opener::OpenerExt;

use super::CommandError;
use crate::state::AppState;

/// A larger picture keeps its glyph.
const PICTURE_CAP: u64 = 20 << 20;

impl AppState {
    /// The directory the received transfer `id` landed in, from the engine's list.
    ///
    /// # Errors
    /// `usage` when nothing received has this id or its directory is gone.
    pub fn received_dir(&self, id: &str) -> Result<PathBuf, CommandError> {
        let inbox = self.inbox();
        let mut all = self.core()?.transfers().into_iter();
        all.find(|t| t.direction == Direction::Received && t.id == id)
            .and_then(|t| t.path)
            .filter(|path| !inbox.away(path) && path.is_dir())
            .ok_or_else(|| CommandError {
                code: "usage",
                message: format!("no received folder for {id}"),
            })
    }

    /// The folder of the first file of the send `id` that is still where it was.
    ///
    /// # Errors
    /// `gone` when none is, or nothing sent has this id.
    pub fn sent_dir(&self, id: &str) -> Result<PathBuf, CommandError> {
        let paths = self.core()?.sent_paths(id);
        let there = paths.iter().find(|path| path.is_file());
        let dir = there.and_then(|path| path.parent());
        dir.map(Path::to_path_buf).ok_or_else(|| CommandError {
            code: "gone",
            message: format!("no file of {id} is where it was"),
        })
    }

    /// What "open the folder" shows of the received `id`: its first file that is there, else the
    /// folder.
    ///
    /// # Errors
    /// As [`AppState::received_dir`].
    pub fn received_shown(&self, id: &str) -> Result<PathBuf, CommandError> {
        let dir = self.received_dir(id)?;
        let mut all = self.core()?.transfers().into_iter();
        let found = all.find(|t| t.direction == Direction::Received && t.id == id);
        let names = found.map(|t| t.names).unwrap_or_default();
        // A name with a directory in it would leave the folder.
        let plain = names
            .iter()
            .filter(|n| Path::new(n).file_name() == Some(n.as_ref()));
        let mut there = plain.map(|n| dir.join(n)).filter(|path| path.is_file());
        Ok(there.next().unwrap_or(dir))
    }

    /// The same of the send `id`: the first of its files still where it was.
    ///
    /// # Errors
    /// As [`AppState::sent_dir`].
    pub fn sent_shown(&self, id: &str) -> Result<PathBuf, CommandError> {
        let paths = self.core()?.sent_paths(id);
        match paths.into_iter().find(|path| path.is_file()) {
            Some(path) => Ok(path),
            None => self.sent_dir(id),
        }
    }

    /// The file `index` of the received transfer `id` as a `data:` URL, when it is a picture the
    /// webview draws.
    ///
    /// # Errors
    /// `usage` when there is no such picture, or it is too large.
    pub fn picture(&self, id: &str, index: usize) -> Result<String, CommandError> {
        let none = || CommandError {
            code: "usage",
            message: format!("no picture {index} for {id}"),
        };
        let dir = self.received_dir(id)?;
        let mut all = self.core()?.transfers().into_iter();
        let found = all.find(|t| t.direction == Direction::Received && t.id == id);
        let name = found.and_then(|t| t.names.into_iter().nth(index));
        // A name with a directory in it would leave the folder.
        let name = name.filter(|n| Path::new(n).file_name() == Some(n.as_ref()));
        let name = name.ok_or_else(none)?;
        let ext = Path::new(&name).extension().and_then(|e| e.to_str());
        let kind = match ext.map(str::to_ascii_lowercase).as_deref() {
            Some("jpg" | "jpeg") => "jpeg",
            Some("png") => "png",
            Some("webp") => "webp",
            Some("gif") => "gif",
            _ => return Err(none()),
        };
        let path = dir.join(name);
        let meta = fs::symlink_metadata(&path).ok();
        meta.filter(|m| m.is_file() && m.len() <= PICTURE_CAP)
            .ok_or_else(none)?;
        let bytes = fs::read(&path).map_err(|_| none())?;
        Ok(format!("data:image/{kind};base64,{}", BASE64.encode(bytes)))
    }
}

fn path_string(picked: FilePath) -> Option<String> {
    let path = picked.into_path().ok()?;
    path.into_os_string().into_string().ok()
}

/// Does `work`, which reads the disk, where one that does not answer holds nothing else.
async fn apart<T: Send + 'static>(
    app: AppHandle,
    work: impl FnOnce(&AppHandle, &AppState) -> Result<T, CommandError> + Send + 'static,
) -> Result<T, CommandError> {
    let done = tokio::task::spawn_blocking(move || work(&app, &app.state::<AppState>()));
    done.await.unwrap_or_else(|e| {
        Err(CommandError {
            code: "io",
            message: e.to_string(),
        })
    })
}

/// Asks the user for files; empty when they cancel.
#[tauri::command]
#[must_use]
pub async fn pick_files(app: AppHandle, window: WebviewWindow) -> Vec<String> {
    let dialog = app.dialog().file().set_parent(&window);
    let picked = dialog.blocking_pick_files();
    picked
        .into_iter()
        .flatten()
        .filter_map(path_string)
        .collect()
}

/// Asks the user for a folder; `None` when they cancel.
#[tauri::command]
#[must_use]
pub async fn pick_folder(app: AppHandle, window: WebviewWindow) -> Option<String> {
    let dialog = app.dialog().file().set_parent(&window);
    let picked = dialog.blocking_pick_folder();
    picked.and_then(path_string)
}

/// Opens the folder of the received transfer `id`.
///
/// # Errors
/// As [`AppState::received_dir`]; `io` when the system does not open it.
#[tauri::command]
pub async fn open_folder(app: AppHandle, id: String) -> Result<(), CommandError> {
    apart(app, move |app, state| {
        open(app, &state.received_shown(&id)?)
    })
    .await
}

/// Opens the folder of the files of the send `id`.
///
/// # Errors
/// As [`AppState::sent_dir`]; `io` when the system does not open it.
#[tauri::command]
pub async fn open_sent(app: AppHandle, id: String) -> Result<(), CommandError> {
    apart(app, move |app, state| open(app, &state.sent_shown(&id)?)).await
}

/// [`AppState::picture`].
///
/// # Errors
/// As there.
#[tauri::command]
pub async fn picture(app: AppHandle, id: String, index: usize) -> Result<String, CommandError> {
    apart(app, move |_, state| state.picture(&id, index)).await
}

/// A file is shown selected in its folder; a folder is opened.
fn open(app: &AppHandle, shown: &Path) -> Result<(), CommandError> {
    let opener = app.opener();
    let folder = shown.parent().filter(|_| shown.is_file());
    let done = match folder {
        // No file manager that can select: the folder, as before.
        Some(folder) => opener
            .reveal_item_in_dir(shown)
            .or_else(|_| opener.open_path(folder.to_string_lossy(), None::<&str>)),
        None => opener.open_path(shown.to_string_lossy(), None::<&str>),
    };
    done.map_err(|e| CommandError {
        code: "io",
        message: e.to_string(),
    })
}
