//! Life without a window: closing keeps the engine running, the app starts with the session,
//! a second start and "send these files" come back to the same process.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tauri::webview::PageLoadEvent;
use tauri::{AppHandle, Emitter, Manager, RunEvent, WebviewWindow, WebviewWindowBuilder};
use tauri_plugin_autostart::ManagerExt;
use tokio::sync::Notify;

use crate::cli::{Send, parse_send};
use crate::commands::CommandError;
use crate::end::end_app;
use crate::notices::{About, Notice, Outside};
use crate::package;
use crate::state::AppState;
use crate::texts;
use crate::theme;

/// The argument the autostart entry passes: no window at login.
pub const HIDDEN: &str = "--hidden";

pub(crate) const WINDOW: &str = "main";
/// Whether a new window waits for its page: Windows shows it white while it makes the web view.
const LATE: bool = cfg!(windows);
/// How long the window waits for its page before it is shown without it.
const LOAD_TIME: Duration = Duration::from_secs(1);
const AUTOSTART_MARKER: &str = "autostart-set";

/// What the window has not taken yet: the files given to `send`, and an order to show Settings.
#[derive(Default)]
pub struct Pending(Mutex<Vec<String>>, AtomicBool);

impl Pending {
    /// Keeps `files` until the window takes them.
    pub fn add(&self, files: &[String]) {
        let mut pending = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        pending.extend_from_slice(files);
    }

    /// Returns the files and forgets them.
    #[must_use]
    pub fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Keeps the order to show Settings until the window takes it.
    pub fn ask_settings(&self) {
        self.1.store(true, Ordering::SeqCst);
    }

    /// Whether Settings were asked for, and forgets it.
    #[must_use]
    pub fn take_settings(&self) -> bool {
        self.1.swap(false, Ordering::SeqCst)
    }
}

/// How long the page has to finish what it holds before the app quits without it.
pub const PAGE_TIME: Duration = Duration::from_secs(2);

/// What a Quit chosen in the tray or the menu does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plan {
    /// Tell the window, which may hold a send, and quit after [`PAGE_TIME`] if it has not.
    AskPage,
    /// There is no window: quit at once.
    Now,
    /// Already quitting.
    Nothing,
}

/// How far quitting has gone: a second Quit must not cut the first one short.
#[derive(Default)]
pub struct Quitting {
    chosen: AtomicBool,
    stopping: AtomicBool,
}

impl Quitting {
    /// What a Quit in the tray or the menu does, with or without a window, also a hidden one.
    #[must_use]
    pub fn chosen(&self, window: bool) -> Plan {
        if self.chosen.swap(true, Ordering::SeqCst) {
            Plan::Nothing
        } else if window {
            Plan::AskPage
        } else {
            Plan::Now
        }
    }

    /// Whether this is the first time the engine is asked to stop for good.
    #[must_use]
    pub fn first(&self) -> bool {
        !self.stopping.swap(true, Ordering::SeqCst)
    }
}

/// Does what `plan` says: `quit` is the one ordered quit, which a page that answered has run already.
pub async fn carry_out(plan: Plan, ask_page: impl FnOnce(), quit: impl Future<Output = ()>) {
    match plan {
        Plan::Nothing => return,
        Plan::AskPage => {
            ask_page();
            tokio::time::sleep(PAGE_TIME).await;
        }
        Plan::Now => {}
    }
    quit.await;
}

/// Whether a start with these arguments shows the window.
#[must_use]
pub fn wants_window(args: &[String]) -> bool {
    !args.iter().skip(1).any(|arg| arg == HIDDEN)
}

/// Whether a launch shows a window at once: not a hidden one without files, nor one that sends.
#[must_use]
pub fn shows_window(args: &[String], send: &Send) -> bool {
    send.to.is_none() && (wants_window(args) || !send.files.is_empty())
}

/// What a start, the first or a later one, asks for: the window, and maybe files to send.
pub fn started(app: &AppHandle, args: &[String], cwd: &Path) {
    #[cfg(windows)]
    if crate::notices::system::started_by_click(app, args) {
        return;
    }
    let Send { to, files } = parse_send(args, cwd);
    if files.is_empty() && (to.is_some() || !wants_window(args)) {
        return;
    }
    let app = app.clone();
    // Not in the caller: making a window inside a plugin or tray callback can deadlock on Windows.
    tauri::async_runtime::spawn(async move {
        if let Some(to) = to
            && sent(&app, &to, &files).await
        {
            return;
        }
        app.state::<Pending>().add(&files);
        // There is nobody to tell when the system gives no window; the next start tries again.
        let _ = show(&app).await;
        if !files.is_empty() {
            // A window that is not listening yet takes the files when it is ready.
            let _ = app.emit("send-files", files);
        }
    });
}

/// Brings the window up.
pub fn open(app: &AppHandle) {
    let app = app.clone();
    // Not in the tray callback, for the same reason as in [`started`].
    tauri::async_runtime::spawn(async move {
        // There is nobody to tell when the system gives no window; the next click tries again.
        let _ = show(&app).await;
    });
}

/// Brings the window up on its Settings.
pub fn open_settings(app: &AppHandle) {
    app.state::<Pending>().ask_settings();
    // A window that is not listening yet takes the order when it is ready.
    let _ = app.emit("open-settings", ());
    open(app);
}

/// Sends without a window and says so; false when the Send screen has to do it.
async fn sent(app: &AppHandle, to: &str, files: &[String]) -> bool {
    let Some(state) = app.try_state::<AppState>() else {
        return false;
    };
    let Some(name) = send_now(&state, to, files).await else {
        return false;
    };
    let title = texts::t("phone.sending_to", &[("name", &name)]);
    let body = texts::tn("thing.files", files.len(), &[]);
    // The send goes on whether the system shows it or not.
    // Not `app.show`: on macOS the handle has its own.
    Outside::show(app, &Notice::new(About::Other, title, body));
    true
}

/// Sends `files` when `to` is one of the user's own devices or folders, and returns its name.
/// `None` for anyone else, an unknown id, a refused send or a selection with a folder.
pub async fn send_now(state: &AppState, to: &str, files: &[String]) -> Option<String> {
    // The window says why; sending the rest would drop the folder without a word.
    if files.iter().any(|file| Path::new(file).is_dir()) {
        return None;
    }
    let all = state.destinations().ok()?;
    let found = all.into_iter().find(|d| d.id == to && d.kind != "person")?;
    let files = files.iter().map(PathBuf::from).collect();
    state.send_files(to, files).await.ok()?;
    Some(found.name)
}

/// Brings the window to the front, making it again if it was closed.
async fn show(app: &AppHandle) -> tauri::Result<()> {
    #[cfg(target_os = "macos")]
    let _one = crate::tray::system::one_window().await;
    #[cfg(any(windows, target_os = "macos"))]
    crate::tray::system::window_is(app, true);
    if let Some(window) = app.get_webview_window(WINDOW) {
        window.unminimize()?;
        window.show()?;
        return focus(&window);
    }
    let config = app.config().app.windows.iter().find(|w| w.label == WINDOW);
    if let Some(config) = config {
        let chosen = app.path().app_data_dir().ok();
        let chosen = chosen.and_then(|dir| theme::recall(&dir));
        let loaded = Arc::new(Notify::new());
        let done = Arc::clone(&loaded);
        let builder = WebviewWindowBuilder::from_config(app, config)?
            .theme(chosen)
            .visible(!LATE)
            .on_page_load(move |_, page| {
                if page.event() == PageLoadEvent::Finished {
                    done.notify_one();
                }
            });
        let window = builder.build()?;
        theme::paint(&window);
        if LATE {
            // A page that is late is not waited for.
            let _ = tokio::time::timeout(LOAD_TIME, loaded.notified()).await;
            window.show()?;
        }
        // Windows may put a new window of a process that is not in front on top without the keyboard.
        focus(&window)?;
    }
    Ok(())
}

/// Gives the window the keyboard, and its page, to which Windows may not have passed it on.
fn focus(window: &WebviewWindow) -> tauri::Result<()> {
    window.set_focus()?;
    window.as_ref().set_focus()
}

/// Keeps the process when the last window closes; [`quit`] exits with a code and is let through.
pub fn on_run_event(app: &AppHandle, event: RunEvent) {
    #[cfg(target_os = "macos")]
    crate::tray::system::run_event(app, &event);
    #[cfg(not(target_os = "macos"))]
    let _ = app;
    if let RunEvent::ExitRequested {
        code: None, api, ..
    } = event
    {
        api.prevent_exit();
    }
}

/// Whether the first run turns "Start with the computer" on: never a binary of the build directory.
#[must_use]
pub fn starts_by_default() -> bool {
    !cfg!(debug_assertions)
}

/// Whether the program at `exe` will still be there at the next login: not on a disk image, nor in
/// the temporary place macOS runs a downloaded app from.
#[must_use]
pub fn stays_there(exe: &Path) -> bool {
    let moved = exe
        .components()
        .any(|c| c.as_os_str() == "AppTranslocation");
    !moved && !exe.starts_with("/Volumes")
}

/// Turns "Start with the computer" on at the first run; later the user's choice stays.
///
/// # Errors
/// When Tauri does not know the user's directories.
pub fn first_run(app: &AppHandle) -> tauri::Result<()> {
    // The Store package starts from its manifest's startup task; there is no registry entry.
    if package::packaged() {
        return Ok(());
    }
    let dir = app.path().app_data_dir()?;
    let marker = dir.join(AUTOSTART_MARKER);
    // A failure leaves no marker, so the next start tries again.
    let lasting = std::env::current_exe().is_ok_and(|exe| stays_there(&exe));
    if starts_by_default() && lasting && !marker.exists() && app.autolaunch().enable().is_ok() {
        // A full disk must not keep the app from starting.
        let _ = fs::create_dir_all(&dir).and_then(|()| fs::write(marker, b""));
    }
    harden(app);
    Ok(())
}

/// Linux: the entry the plugin wrote stays in the home after the package is removed.
fn harden(app: &AppHandle) {
    #[cfg(target_os = "linux")]
    if let (Ok(config), Ok(exe)) = (app.path().config_dir(), std::env::current_exe()) {
        crate::integration::harden_autostart(&config, &exe);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = app;
}

fn failed(error: &impl ToString) -> CommandError {
    CommandError {
        code: "autostart",
        message: error.to_string(),
    }
}

/// The page's language, for the notifications and the menus Rust writes.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri hands a command its arguments by value.
pub fn set_language(app: AppHandle, locale: String, chosen: bool) {
    let dir = app.path().app_data_dir();
    let another = dir.is_ok_and(|dir| texts::keep(&dir, &locale, chosen));
    #[cfg(any(windows, target_os = "macos"))]
    if another {
        crate::tray::system::speak(&app);
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = another;
}

/// Whether the app starts with the session; `None` when that is not the app's to say nor to change: the
/// Store package's startup task is turned off in the system's own settings.
///
/// # Errors
/// Code `autostart` when the system does not say.
#[tauri::command]
pub async fn autostart(app: AppHandle) -> Result<Option<bool>, CommandError> {
    // The package's startup task is enabled by the manifest: nothing to change here.
    if package::packaged() {
        return Ok(None);
    }
    let on = app.autolaunch().is_enabled();
    on.map(Some).map_err(|e| failed(&e))
}

/// Turns "Start with the computer" on or off.
///
/// # Errors
/// Code `autostart` when the system does not take it.
#[tauri::command]
pub async fn set_autostart(app: AppHandle, enabled: bool) -> Result<(), CommandError> {
    if package::packaged() {
        return Err(CommandError {
            code: "autostart",
            message: "Windows manages startup for the Store package".to_owned(),
        });
    }
    let launch = app.autolaunch();
    let done = if enabled {
        launch.enable()
    } else {
        launch.disable()
    };
    harden(&app);
    done.map_err(|e| failed(&e))
}

/// The files waiting for the Send screen; each is given once.
#[tauri::command]
#[must_use]
pub async fn take_pending_files(app: AppHandle) -> Vec<String> {
    app.state::<Pending>().take()
}

/// Whether the menu bar asked for Settings; each order is given once.
#[tauri::command]
#[must_use]
pub async fn take_pending_settings(app: AppHandle) -> bool {
    app.state::<Pending>().take_settings()
}

/// Stops the engine and ends the process, within 3 s whatever happens.
#[tauri::command]
pub async fn quit(app: AppHandle) {
    if !app.state::<Quitting>().first() {
        return;
    }
    end_app(&app, || app.exit(0)).await;
}

/// A Quit that asks nobody: the page finishes first.
pub async fn request_quit(app: AppHandle) {
    let window = app.get_webview_window(WINDOW).is_some();
    let plan = app.state::<Quitting>().chosen(window);
    let ask = || {
        // A page that does not hear it is not waited for longer than the others.
        let _ = app.emit_to(WINDOW, "quit-requested", ());
    };
    carry_out(plan, ask, quit(app.clone())).await;
}
