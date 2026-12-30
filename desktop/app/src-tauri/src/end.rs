//! The end of the app, which nothing holds back for long.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager};

use crate::background;
use crate::state::AppState;

/// How long the engine has to stop when the app ends, and how long the end takes at most.
const STOP_TIME: Duration = Duration::from_millis(2500);
const END_TIME: Duration = Duration::from_secs(3);

/// Ends the app: `exit` after `stop`, which has [`STOP_TIME`]; `kill` after `END_TIME` when the process
/// is still there, from a thread of its own, as a disk that hangs may hold all the others.
pub async fn end(
    stop: impl Future<Output = ()>,
    exit: impl FnOnce(),
    kill: impl FnOnce() + Send + 'static,
) {
    std::thread::spawn(move || {
        std::thread::sleep(END_TIME);
        kill();
    });
    // What is cut here goes on at the next start.
    let _ = tokio::time::timeout(STOP_TIME, stop).await;
    exit();
}

/// [`end`] of the engine of `app` and of this process.
pub async fn end_app(app: &AppHandle, exit: impl FnOnce()) {
    end(app.state::<AppState>().close(), exit, || {
        std::process::exit(0)
    })
    .await;
}

/// Linux: the end of the session and the removal of the package ask with SIGTERM, which would otherwise end
/// the app at once.
#[cfg(target_os = "linux")]
pub async fn quit_when_asked(app: AppHandle) {
    use tokio::signal::unix::{SignalKind, signal};

    // Refused, it ends the app at once, as before.
    if let Ok(mut asked) = signal(SignalKind::terminate())
        && asked.recv().await.is_some()
    {
        crate::background::request_quit(app).await;
    }
}

/// How long the page has to take the order to ask before the app quits without its question.
const ASK_TIME: Duration = Duration::from_secs(5);

/// The order to ask whether to quit, which the window has not taken yet.
#[derive(Default)]
pub struct Asked(AtomicBool);

impl Asked {
    /// Keeps the order until the window takes it.
    pub fn ask(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    /// Whether there is one, and forgets it.
    #[must_use]
    pub fn take(&self) -> bool {
        self.0.swap(false, Ordering::SeqCst)
    }
}

/// The Quit of the tray and of the menu: the window asks, as its own Quit does. A page that does not take
/// the order must not keep the app from ending.
pub async fn ask_quit(app: AppHandle) {
    app.state::<Asked>().ask();
    background::open(&app);
    // A window that is not listening yet takes the order when it is ready.
    let _ = app.emit("quit-asked", ());
    tokio::time::sleep(ASK_TIME).await;
    if app.state::<Asked>().take() {
        background::request_quit(app).await;
    }
}

/// Whether the tray or the menu asked to quit; each order is given once.
#[tauri::command]
#[must_use]
pub async fn take_pending_quit(app: AppHandle) -> bool {
    app.state::<Asked>().take()
}
