//! The "Send to" menu of the Explorer: see [`super::send_to`].

use std::io;
use std::path::Path;

use mslnk::ShellLink;
use tauri::Manager;
use windows_registry::CURRENT_USER;

use super::send_to;
use crate::menus;
use crate::notices::link;
use crate::package;
use crate::state::AppState;

/// Writes the shortcuts at start, so that they follow the app when it moves.
pub fn first_start(app: &tauri::AppHandle) {
    write_menus(app);
    register_notices();
}

/// Says to Windows which program a click on a notice opens. The installer writes the same; this covers an
/// app that has moved. The Store package declares it in its manifest.
fn register_notices() {
    if package::packaged() || cfg!(debug_assertions) {
        return;
    }
    // Without it a click on a notice does nothing; the next start tries again.
    let _ = std::env::current_exe().map(|exe| register(&exe));
}

fn register(exe: &Path) -> windows_registry::Result<()> {
    let key = format!(r"Software\Classes\{}", link::SCHEME);
    let scheme = CURRENT_USER.create(&key)?;
    scheme.set_string("", "URL:Homeflight")?;
    scheme.set_string("URL Protocol", "")?;
    let open = scheme.create(r"shell\open\command")?;
    open.set_string("", link::command(exe))
}

/// Writes `Homeflight.lnk` and one shortcut for each destination.
pub fn write_menus(app: &tauri::AppHandle) {
    // `data_dir` is `%APPDATA%`.
    let (Ok(data), Ok(exe)) = (app.path().data_dir(), std::env::current_exe()) else {
        return;
    };
    let Some(name) = exe.file_name().and_then(|name| name.to_str()) else {
        return;
    };
    let state = app.try_state::<AppState>();
    let all = state.and_then(|state| state.destinations().ok());
    let wanted = all.map(|all| send_to::shortcuts(&menus::entries(&all)));
    let dir = data.join(r"Microsoft\Windows\SendTo");
    send_to::sync(&dir, name, wanted.as_deref(), |path, arguments| {
        shortcut(&exe, path, arguments)
    });
}

/// Writes at `path` a shortcut that starts `target` with `arguments` and has its icon.
///
/// # Errors
/// When the target cannot be read or the shortcut cannot be written.
pub fn shortcut(target: &Path, path: &Path, arguments: &str) -> io::Result<()> {
    let mut link = ShellLink::new(target).map_err(io::Error::other)?;
    link.set_arguments(Some(arguments.to_owned()));
    link.set_icon_location(target.to_str().map(str::to_owned));
    link.create_lnk(path).map_err(io::Error::other)
}
