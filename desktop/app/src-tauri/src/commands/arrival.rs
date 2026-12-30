//! What arrived, and the pages of the website: performing what the engine decided, and the buttons of the Received screen.
//! Everything is read from the engine's record of an id; nothing to open comes from the caller.

use std::path::Path;
use std::time::Duration;

use hf_delivery::{Act, Action, CODE_CLEAR_AFTER};
use serde::Deserialize;
use tauri::{AppHandle, State};
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_opener::OpenerExt;

use super::CommandError;
use crate::state::AppState;
use crate::texts;

/// What of the system is used on what arrived.
pub trait Opener: Clone + Send + 'static {
    /// Opens a URL in the browser; false when the system does not.
    fn url(&self, url: &str) -> bool;
    /// Shows a folder; false when the system does not.
    fn folder(&self, dir: &Path) -> bool;
    /// The text the clipboard holds.
    fn copied(&self) -> Option<String>;
    /// Writes the clipboard; false when the system does not take it.
    fn set_clipboard(&self, text: String) -> bool;
}

impl Opener for AppHandle {
    fn url(&self, url: &str) -> bool {
        self.opener().open_url(url, None::<&str>).is_ok()
    }

    fn folder(&self, dir: &Path) -> bool {
        let dir = dir.to_string_lossy();
        self.opener().open_path(dir, None::<&str>).is_ok()
    }

    fn copied(&self) -> Option<String> {
        self.clipboard().read_text().ok()
    }

    fn set_clipboard(&self, text: String) -> bool {
        self.clipboard().write_text(text).is_ok()
    }
}

fn refused(code: &'static str, message: &str) -> CommandError {
    CommandError {
        code,
        message: message.to_owned(),
    }
}

fn done(worked: bool) -> Result<(), CommandError> {
    if worked {
        Ok(())
    } else {
        Err(refused("io", "the system did not do it"))
    }
}

impl AppState {
    /// Performs `action` on what was received as `id` when it is automatic; the others wait for the
    /// user.
    ///
    /// # Errors
    /// Those of the method of its act.
    pub fn perform(
        &self,
        opener: &impl Opener,
        id: &str,
        action: Action,
    ) -> Result<(), CommandError> {
        let Action::Auto(act) = action else {
            return Ok(());
        };
        match act {
            Act::OpenLink => self.open_link(opener, id),
            Act::Copy | Act::CopyCode => self.copy_text(opener, id),
            Act::OpenFile => self.open_file(opener, id),
        }
    }

    /// Opens the link of the note received as `id`.
    ///
    /// # Errors
    /// `usage` when nothing received with this id has a link; `io` when the system does not open it.
    pub fn open_link(&self, opener: &impl Opener, id: &str) -> Result<(), CommandError> {
        let link = self.core()?.note_link(id);
        let link = link.ok_or_else(|| refused("usage", "nothing received has that link"))?;
        done(opener.url(&link))
    }

    /// Copies the text of the note sent or received as `id`; a one-time code leaves the clipboard later.
    ///
    /// # Errors
    /// `usage` when no note with this id has a text; `io` when the clipboard is not written.
    pub fn copy_text(&self, opener: &impl Opener, id: &str) -> Result<(), CommandError> {
        let found = self.core()?.transfers().into_iter().find(|t| t.id == id);
        let code = matches!(
            found.as_ref().and_then(|t| t.action),
            Some(Action::Auto(Act::CopyCode) | Action::Button(Act::CopyCode))
        );
        let text = found.and_then(|t| t.note?.text);
        let text = text.ok_or_else(|| refused("usage", "no note has that text"))?;
        done(opener.set_clipboard(text.clone()))?;
        if code {
            let later = clear_after(opener.clone(), text, CODE_CLEAR_AFTER);
            tauri::async_runtime::spawn(later);
        }
        Ok(())
    }

    /// Shows the folder of the files received as `id`; no file is opened.
    ///
    /// # Errors
    /// As [`AppState::received_dir`]; `io` when the system does not open it.
    pub fn open_file(&self, opener: &impl Opener, id: &str) -> Result<(), CommandError> {
        done(opener.folder(&self.received_dir(id)?))
    }
}

/// Empties the clipboard after `wait`, if it still holds `text`.
pub async fn clear_after(opener: impl Opener, text: String, wait: Duration) {
    tokio::time::sleep(wait).await;
    if opener.copied().as_ref() == Some(&text) {
        opener.set_clipboard(String::new());
    }
}

/// [`AppState::open_link`].
///
/// # Errors
/// As there.
#[tauri::command]
pub async fn open_link(
    app: AppHandle,
    state: State<'_, AppState>,
    record_id: String,
) -> Result<(), CommandError> {
    state.open_link(&app, &record_id)
}

/// [`AppState::copy_text`].
///
/// # Errors
/// As there.
#[tauri::command]
pub async fn copy_text(
    app: AppHandle,
    state: State<'_, AppState>,
    record_id: String,
) -> Result<(), CommandError> {
    state.copy_text(&app, &record_id)
}

/// A page of the website that Settings opens.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Page {
    /// What is known of who uses the app.
    Privacy,
    /// The terms of use.
    Terms,
}

impl Page {
    /// Its address in `lang`, a code of the catalogues: English has no folder of its own.
    #[must_use]
    pub fn url(self, lang: &str) -> String {
        let page = match self {
            Page::Privacy => "privacy",
            Page::Terms => "terms",
        };
        let folder = if lang == "en" {
            String::new()
        } else {
            format!("{lang}/")
        };
        format!("https://homeflight.app/{folder}{page}/")
    }
}

/// Opens `page` in the browser, in the user's language.
///
/// # Errors
/// `io` when the system does not open it.
#[tauri::command]
pub async fn open_page(app: AppHandle, page: Page) -> Result<(), CommandError> {
    done(app.url(&page.url(texts::current())))
}
