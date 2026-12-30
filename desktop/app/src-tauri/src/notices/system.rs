//! The notices as the system shows them, their click, and the device that joined, kept for Home.

use std::fs;
use std::path::Path;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use hf_core::api::Destination;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tauri::{AppHandle, Emitter, Manager};

use super::{About, Notice, Notices, Outside};
use crate::background;
use crate::inbox::Inbox;
use crate::state::AppState;

/// The file that keeps the last device that joined by itself, for Home to say so that day.
const NEW_DEVICE: &str = "new-device";

impl Outside for AppHandle {
    fn destinations(&self) -> Option<Vec<Destination>> {
        let state = self.try_state::<AppState>()?;
        Some(state.core().ok()?.destinations())
    }

    fn inbox(&self) -> Option<Inbox> {
        Some(self.try_state::<AppState>()?.inbox())
    }

    fn invited(&self, id: &str) -> Option<String> {
        self.try_state::<AppState>()?.invited(id)
    }

    #[cfg(windows)]
    fn show(&self, notice: &Notice) {
        super::toast::show(self, notice);
    }

    #[cfg(target_os = "linux")]
    fn show(&self, notice: &Notice) {
        super::linux::show(self, notice);
    }

    #[cfg(target_os = "macos")]
    fn show(&self, notice: &Notice) {
        super::mac::show(self, notice);
    }

    fn joined(&self, name: &str) {
        let at = SystemTime::now().duration_since(UNIX_EPOCH);
        let device = NewDevice {
            name: name.to_owned(),
            at: at.map_or(0, |d| d.as_secs()),
        };
        if let Ok(dir) = self.path().app_data_dir() {
            device.keep(&dir);
        }
        // A window that is not there asks when it opens.
        let _ = self.emit("hf", json!({ "kind": "newDevice", "device": device }));
    }
}

/// The last device of mine that joined by itself.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewDevice {
    /// Its name.
    pub name: String,
    /// When, in Unix seconds.
    pub at: u64,
}

impl NewDevice {
    /// Keeps it in `dir`; on failure only a window that is open says it.
    pub fn keep(&self, dir: &Path) {
        let _ = fs::write(dir.join(NEW_DEVICE), json!(self).to_string());
    }

    /// What [`NewDevice::keep`] left in `dir`.
    #[must_use]
    pub fn kept(dir: &Path) -> Option<Self> {
        serde_json::from_slice(&fs::read(dir.join(NEW_DEVICE)).ok()?).ok()
    }
}

/// The last device that joined by itself, for Home.
#[tauri::command]
#[must_use]
pub async fn new_device(app: AppHandle) -> Option<NewDevice> {
    NewDevice::kept(&app.path().app_data_dir().ok()?)
}

/// Says that a send of a page nobody sees could not be made. The engine may have said the same of
/// that send already.
#[tauri::command]
pub async fn notify_failure(app: AppHandle, title: String) {
    let notice = Notice::new(About::Failure, title, String::new());
    let notices = app.state::<Notices>();
    notices.say(&notice, Instant::now(), &app);
}

/// Whether these arguments are of a click on a notice (`link`), which is then done; nothing else is read
/// of them.
#[cfg(windows)]
pub(crate) fn started_by_click(app: &AppHandle, args: &[String]) -> bool {
    let click = super::link::opened(args);
    if let Some(ask) = click {
        clicked(app, ask);
    }
    click.is_some()
}

/// A click on a notice opens the window on Home, and a first send shows its question.
pub(super) fn clicked(app: &AppHandle, ask: bool) {
    background::open(app);
    // A window that is only now being made starts there.
    let _ = app.emit("hf", json!({ "kind": "noticeOpened", "ask": ask }));
}
