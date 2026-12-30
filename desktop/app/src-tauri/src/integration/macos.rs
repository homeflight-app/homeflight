//! The Finder's Quick Action: see [`super::service`]. And the start with the session, which macOS keeps
//! by the app's path.

use std::fs;

use tauri::Manager;
use tauri_plugin_autostart::ManagerExt;

use super::service;
use crate::background::{starts_by_default, stays_there};

/// Installs the service at start, so that it follows the app when it moves, as the start with the
/// session does if it is on.
pub fn first_start(app: &tauri::AppHandle) {
    let exe = std::env::current_exe().and_then(fs::canonicalize);
    let (Ok(home), Ok(path)) = (app.path().home_dir(), exe) else {
        return;
    };
    let Some(exe) = path.to_str() else {
        return;
    };
    // There is nobody to tell when it cannot be written; sending from the app still works.
    let _ = service::install(&home.join("Library/Services"), exe);
    let agent = format!("Library/LaunchAgents/{}.plist", app.package_info().name);
    let moved = fs::read_to_string(home.join(agent)).is_ok_and(|a| !service::starts(&a, exe));
    // Not a development build, which would take the place of the installed one.
    if moved && starts_by_default() && stays_there(&path) {
        // On failure the next start tries again.
        let _ = app.autolaunch().enable();
    }
}
