//! The chosen folder, followed while the app runs: a change that waited, a disk that went or came back.

use std::fs;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use hf_core::transfers::space;
use serde_json::json;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::disk;
use crate::notices::{About, Notice, Notices};
use crate::state::AppState;
use crate::texts::t;

/// How often a change that waits is tried, and how often a folder that went or came is looked for.
const SOON: Duration = Duration::from_secs(2);
const LOOK: Duration = Duration::from_secs(30);
/// How often a mounted disk is asked whether it still is: what arrives once it went lands in the empty
/// folder of its place, and is hidden when it is back.
const GLANCE: Duration = Duration::from_secs(1);
/// The file of the home that is there while the folder for what arrives is refused.
pub(crate) const REFUSED: &str = "downloads-refused";

impl AppState {
    /// Whether [`AppState::settle`] is to be tried again soon: a change waits, or a stop that did not
    /// end in time has left the engine without its start.
    #[must_use]
    pub fn unsettled(&self) -> bool {
        let stopping = self.changing.try_lock().map_or(true, |stop| stop.is_some());
        stopping || self.inbox().waits()
    }

    /// Ends when the disk of the chosen folder is no longer mounted. One that does not answer is left
    /// to [`AppState::settle`].
    /// Never without such a disk: [`AppState::rest`] ends when that changes.
    async fn unmounted(&self) {
        loop {
            let inbox = self.inbox();
            let Some(mount) = inbox.mount.filter(|_| inbox.there) else {
                return std::future::pending().await;
            };
            tokio::time::sleep(GLANCE).await;
            let place = mount.clone();
            if disk::asked(&mount, move || disk::is_mounted(&place)).await == Some(false) {
                return;
            }
        }
    }

    /// Looks whether the system lets the app save where what arrives goes. A chosen folder that is refused
    /// gives way to the usual one, so it is that one. On macOS the first look makes the system ask the user:
    /// it waits until something has come, unless the user said no before, which the system remembers.
    pub async fn look_refused(&self) -> bool {
        let used = self.inbox().used;
        let may = !cfg!(target_os = "macos") || space::asked() || self.is_refused();
        let folder = used.clone();
        // One that does not answer, as while the system asks the user, stays as it was.
        if may && let Some(refused) = disk::asked(&used, move || space::refused(&folder)).await {
            self.refused.store(refused, Ordering::SeqCst);
        }
        self.is_refused()
    }

    /// Whether the user is to be told of a refusal now: once for each, also over the starts of the app.
    #[must_use]
    pub fn news_of_refusal(&self) -> bool {
        let kept = (self.options)().home.join(REFUSED);
        if self.is_refused() {
            // Where it cannot be kept it would be told at every look: the window and the tray say it.
            return !kept.exists() && fs::write(kept, b"").is_ok();
        }
        let _ = fs::remove_file(kept);
        false
    }

    /// What [`AppState::look_refused`] said last.
    #[must_use]
    pub fn is_refused(&self) -> bool {
        self.refused.load(Ordering::SeqCst)
    }

    /// Waits until [`AppState::settle`] is to be tried again.
    pub async fn rest(&self) {
        let limit = if self.unsettled() { SOON } else { LOOK };
        tokio::select! {
            () = tokio::time::sleep(limit) => {}
            // The user chooses another one meanwhile.
            () = self.chosen.notified() => {}
            () = self.unmounted() => {}
        }
    }
}

/// Follows the chosen folder while the app runs.
pub async fn follow(app: &AppHandle) {
    let state = app.state::<AppState>();
    let mut told = (state.inbox().view(), state.is_refused());
    loop {
        state.settle().await;
        let now = (state.inbox().view(), state.look_refused().await);
        if state.news_of_refusal()
            && let Some(notices) = app.try_state::<Notices>()
        {
            let title = t("home.downloads_refused", &[]);
            let notice = Notice::new(About::Failure, title, String::new());
            notices.say(&notice, Instant::now(), app);
        }
        if now != told {
            #[cfg(any(windows, target_os = "macos"))]
            if now.1 != told.1 {
                crate::tray::system::speak(app);
            }
            // A window that is not there asks when it opens.
            let _ = app.emit("hf", json!({ "kind": "inbox" }));
            told = now;
        }
        state.rest().await;
    }
}

/// Whether nothing that arrives can be saved, as the system does not let the app.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri hands a command its arguments by value.
#[must_use]
pub fn inbox_refused(state: State<'_, AppState>) -> bool {
    state.is_refused()
}
