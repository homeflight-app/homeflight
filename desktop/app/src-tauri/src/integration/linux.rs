//! elementary Files and Dolphin get the system files of the `.deb`; Nautilus has no system-wide
//! menu file, so it gets a script in the user's directory at the first start.

use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use tauri::Manager;

use crate::menus;
use crate::state::AppState;

/// Nautilus shows the script's file name in its menu.
const NAME: &str = "Send with Homeflight";
/// The script Homeflight writes; the same file is in `linux/` for the `.deb`.
pub(crate) const SCRIPT: &str = include_str!("../../linux/nautilus-send.sh");
/// Only a script whose second line is this marker is ever replaced.
pub(crate) const MARKER: &str = "# written by Homeflight";

/// Makes the autostart entry under `config` one the session skips once `exe` is gone.
pub fn harden_autostart(config: &Path, exe: &Path) {
    let entry = config.join("autostart/Homeflight.desktop");
    let (Ok(text), Some(exe)) = (fs::read_to_string(&entry), exe.to_str()) else {
        return;
    };
    // Not an entry of another build of the app.
    if !text.contains(&format!("Exec={exe} ")) || text.contains("\nTryExec=") {
        return;
    }
    // Without it the entry starts as before.
    let _ = fs::write(entry, format!("{}\nTryExec={exe}\n", text.trim_end()));
}

/// Writes the Nautilus script for the user when Nautilus is installed, and never replaces a file
/// that Homeflight did not write.
pub fn first_start(app: &tauri::AppHandle) {
    let Ok(home) = app.path().home_dir() else {
        return;
    };
    // There is nobody to tell when it cannot be written; sending from the app still works.
    let _ = nautilus_script(&home);
    write_menus(app);
}

/// Writes one file-manager entry for each destination.
pub fn write_menus(app: &tauri::AppHandle) {
    let (Ok(home), Some(state)) = (app.path().home_dir(), app.try_state::<AppState>()) else {
        return;
    };
    // Without the engine the list is unknown, not empty: the entries stay.
    if let Ok(all) = state.destinations() {
        menus::write(&home, &menus::entries(&all));
    }
}

/// Writes the script into `home` when `~/.local/share/nautilus` exists, and only over a script
/// that Homeflight wrote.
///
/// # Errors
/// When the script cannot be written.
pub fn nautilus_script(home: &Path) -> io::Result<()> {
    let nautilus = home.join(".local/share/nautilus");
    if !nautilus.is_dir() {
        return Ok(());
    }
    let path = nautilus.join("scripts").join(NAME);
    match fs::read_to_string(&path) {
        // A script of the user's own with the same name, a directory, a file we cannot read.
        Ok(existing) if !is_ours(&existing) => return Ok(()),
        Ok(existing) if existing == SCRIPT => return Ok(()),
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(_) => return Ok(()),
    }
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(&path, SCRIPT)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755))
}

/// Whether the second line, after the shebang, is Homeflight's marker.
fn is_ours(script: &str) -> bool {
    script.lines().nth(1) == Some(MARKER)
}
