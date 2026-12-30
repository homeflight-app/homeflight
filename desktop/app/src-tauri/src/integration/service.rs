//! macOS: the Quick Action of the Finder, a workflow bundle in `~/Library/Services`.

use std::fs;
use std::io;
use std::path::Path;

use crate::background::stays_there;

/// The bundle's directory name.
pub const NAME: &str = "Send with Homeflight.workflow";
/// Only a bundle whose `Info.plist` has this key is ever replaced.
const MARKER: &str = "<key>HomeflightService</key>";
/// Where the bundle's script expects the app.
const PLACEHOLDER: &str = "\"/Applications/Homeflight.app/Contents/MacOS/homeflight\"";

macro_rules! bundled {
    ($path:literal) => {
        (
            $path,
            include_str!(concat!("../../macos/Send with Homeflight.workflow/", $path)),
        )
    };
}

/// `Info.plist` first: a bundle half written is already known as ours.
const FILES: [(&str, &str); 9] = [
    bundled!("Contents/Info.plist"),
    bundled!("Contents/document.wflow"),
    bundled!("Contents/Resources/en.lproj/ServicesMenu.strings"),
    bundled!("Contents/Resources/es.lproj/ServicesMenu.strings"),
    bundled!("Contents/Resources/gl.lproj/ServicesMenu.strings"),
    bundled!("Contents/Resources/fr.lproj/ServicesMenu.strings"),
    bundled!("Contents/Resources/de.lproj/ServicesMenu.strings"),
    bundled!("Contents/Resources/pt.lproj/ServicesMenu.strings"),
    bundled!("Contents/Resources/it.lproj/ServicesMenu.strings"),
];

/// Writes the bundle into `services` for the app whose executable is `exe`. A bundle of the same
/// name that Homeflight did not write is left as it is, and nothing is written for an app that will
/// not be there later.
///
/// # Errors
/// When a file of the bundle cannot be written.
pub fn install(services: &Path, exe: &str) -> io::Result<()> {
    if !stays_there(Path::new(exe)) {
        return Ok(());
    }
    let bundle = services.join(NAME);
    match fs::symlink_metadata(&bundle) {
        Ok(_) => {
            let info = fs::read_to_string(bundle.join(FILES[0].0));
            if !info.is_ok_and(|info| info.contains(MARKER)) {
                return Ok(());
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    // One shell word, whatever the folder of the app is called, then escaped for XML.
    let word = format!("'{}'", exe.replace('\'', r"'\''"));
    let word = xml(&word);
    // Only the Portuguese of Portugal found it there.
    let _ = fs::remove_dir_all(bundle.join("Contents/Resources/pt_PT.lproj"));
    for (name, content) in FILES {
        let path = bundle.join(name);
        let content = content.replace(PLACEHOLDER, &word);
        if fs::read_to_string(&path).is_ok_and(|old| old == content) {
            continue;
        }
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(path, content)?;
    }
    Ok(())
}

fn xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Whether the Launch Agent `agent`, as the autostart plugin writes it, starts the app whose
/// executable is `exe`.
#[must_use]
pub fn starts(agent: &str, exe: &str) -> bool {
    agent.contains(&format!("<string>{}</string>", xml(exe)))
}
