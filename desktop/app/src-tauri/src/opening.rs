//! The engine that could not be opened: tried again, by itself too, or started over.

use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use hf_core::Error;
use hf_core::api::{Core, Options};
use hf_core::start_over::set_aside;
use tauri::{AppHandle, Manager};

use crate::background;
use crate::commands::CommandError;
use crate::state::{AppState, begin, reopening};
use crate::vault::keyring_locked;

/// How often an engine that is closed is tried again by itself.
const EVERY: Duration = Duration::from_secs(15);
/// How long a start without a window waits before it says that nothing can be received: at login the
/// keyring may come a moment later than the app.
const QUIET: Duration = Duration::from_mins(1);

impl AppState {
    /// Opens the engine that could not be opened, as once the user lets the app read its key; whether it
    /// did. One that is open, or that somebody is opening, stays.
    ///
    /// # Errors
    /// Why it still cannot be opened.
    pub async fn open_again(&self) -> Result<bool, CommandError> {
        let Ok(_one) = self.changing.try_lock() else {
            return Ok(false);
        };
        if self.closed.load(Ordering::SeqCst) || self.core().is_ok() {
            return Ok(false);
        }
        self.open_after(|_| Ok(())).await.map(|()| true)
    }

    /// Puts aside a state that can never be opened again, without its key, damaged or not what this version
    /// reads, and opens the engine as a new device. Nothing is deleted. One of a newer version stays: that
    /// version opens it.
    ///
    /// # Errors
    /// `usage` when the engine is open, or closed for something that may pass; those of
    /// [`AppState::open_again`].
    pub async fn start_over(&self) -> Result<(), CommandError> {
        let Ok(_one) = self.changing.try_lock() else {
            return Err(reopening());
        };
        let lost = |why: CommandError| matches!(why.code, "keyMissing" | "keyDamaged" | "json");
        if self.closed.load(Ordering::SeqCst) || !self.core().is_err_and(lost) {
            let why = "the state of this device may still be opened".to_owned();
            return Err(Error::Usage(why).into());
        }
        // What closed it may be some seconds old: one more look, before anything is put aside.
        match self.open_after(|_| Ok(())).await {
            Err(why) if lost(why.clone()) => {}
            other => return other,
        }
        self.open_after(|home| set_aside(home).map(drop)).await
    }

    /// Opens the engine after `first`. Only while `changing` is held.
    async fn open_after(
        &self,
        first: impl FnOnce(&Path) -> Result<(), Error> + Send + 'static,
    ) -> Result<(), CommandError> {
        let options = Options {
            inbox: self.inbox().used,
            ..(self.options)()
        };
        // The keyring may ask the user, and waits for them.
        let opened = tokio::task::spawn_blocking(move || {
            first(&options.home)?;
            Core::open(options)
        });
        let opened = opened.await;
        let opened = opened.map_err(|e| Error::Io(std::io::Error::other(e)))?;
        let result = opened.map_err(CommandError::from);
        let told = result.as_ref().map(drop).map_err(Clone::clone);
        self.put(Some(result));
        told
    }
}

/// What follows once the engine is open, as on the start of the app.
async fn opened(app: &AppHandle) {
    begin(app).await;
    #[cfg(not(target_os = "macos"))]
    crate::integration::write_menus(app);
    #[cfg(any(windows, target_os = "macos"))]
    crate::tray::system::speak(app);
}

/// [`AppState::open_again`], and what follows it.
///
/// # Errors
/// Why it still cannot be opened.
#[tauri::command]
pub async fn open_again(app: AppHandle) -> Result<(), CommandError> {
    if app.state::<AppState>().open_again().await? {
        opened(&app).await;
    }
    Ok(())
}

/// [`AppState::start_over`], and what follows it.
///
/// # Errors
/// As there.
#[tauri::command]
pub async fn start_over(app: AppHandle) -> Result<(), CommandError> {
    app.state::<AppState>().start_over().await?;
    opened(&app).await;
    Ok(())
}

/// Whether trying again an engine closed for `code` asks the user nothing: nobody wants a password
/// question every few seconds. `locked` is what the keyring says of itself, and only Linux's does; where
/// `silent`, reading a key never asks.
#[must_use]
pub fn asks_nobody(code: &str, locked: Option<bool>, silent: bool) -> bool {
    let of_the_keyring = matches!(code, "noKeyring" | "keyringLocked");
    locked.map_or(silent || !of_the_keyring, |locked| !locked)
}

/// Tries an engine that the start left closed until it opens. After a start without a window (`hidden`)
/// the window comes up once if it stays closed: it says why, and nobody else would.
pub async fn keep_opening(app: AppHandle, hidden: bool) {
    let state = app.state::<AppState>();
    let since = Instant::now();
    let mut silent = hidden;
    // The start asked nothing of a keyring that is closed: this is the one time it is asked for.
    let mut ask = cfg!(target_os = "macos") || locked_now().await == Some(true);
    while let Err(why) = state.core() {
        if state.closed.load(Ordering::SeqCst) {
            return;
        }
        let ask = std::mem::take(&mut ask);
        if (ask || asks_nobody(why.code, locked_now().await, cfg!(windows)))
            && state.open_again().await == Ok(true)
        {
            opened(&app).await;
            // A window that is there says it is closed.
            if let Some(window) = app.get_webview_window(background::WINDOW) {
                let _ = window.reload();
            }
            return;
        }
        if silent && since.elapsed() >= QUIET {
            silent = false;
            background::open(&app);
        }
        tokio::time::sleep(EVERY).await;
    }
}

async fn locked_now() -> Option<bool> {
    let asked = tokio::task::spawn_blocking(keyring_locked);
    asked.await.ok().flatten()
}
