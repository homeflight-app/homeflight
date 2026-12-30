//! "Send to <destination>" in the file managers: files in the user's directory, one set for the
//! destinations of now (Windows: see `integration::send_to`). Only ids of hexadecimal shape reach a command; a label is only a name.

#[cfg(target_os = "linux")]
use std::fmt::Write as _;
#[cfg(target_os = "linux")]
use std::fs;
#[cfg(target_os = "linux")]
use std::os::unix::fs::PermissionsExt;
#[cfg(target_os = "linux")]
use std::path::Path;

use crate::cli::is_id;
use crate::commands::destinations::Destination;
#[cfg(target_os = "linux")]
use crate::integration::{MARKER, SCRIPT};
#[cfg(target_os = "linux")]
use crate::texts;

const MOST: usize = 12;
const LABEL: usize = 40;

/// One menu entry.
#[derive(Debug, PartialEq, Eq)]
pub struct Entry {
    /// The destination's id.
    pub id: String,
    /// What the menu shows: clean and unique.
    pub label: String,
}

/// The first [`MOST`] destinations, in the engine's order.
#[must_use]
pub fn entries(destinations: &[Destination]) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();
    for d in destinations
        .iter()
        .filter(|d| !d.ended && is_id(&d.id))
        .take(MOST)
    {
        let base = label(d);
        let mut label = base.clone();
        let mut n = 1;
        while entries.iter().any(|e| e.label == label) {
            n += 1;
            label = format!("{base} ({n})");
        }
        let id = d.id.clone();
        entries.push(Entry { id, label });
    }
    entries
}

/// The name without what would break a desktop file or a file name.
fn label(d: &Destination) -> String {
    let full = match &d.folder {
        Some(folder) => format!("{} · {folder}", d.name),
        None => d.name.clone(),
    };
    let clean: String = full
        .chars()
        .filter(|c| !c.is_control() && !"/\\=;[]\u{2028}\u{2029}".contains(*c))
        .take(LABEL)
        .collect();
    // A leading dot would hide the script, or name a directory.
    let clean = clean.trim().trim_start_matches('.').trim();
    if clean.is_empty() {
        "Homeflight".to_owned()
    } else {
        clean.to_owned()
    }
}

#[cfg(target_os = "linux")]
/// Makes Homeflight's files under `home` say `entries`. A file that cannot be written is left as
/// it is: sending from the app still works.
pub fn write(home: &Path, entries: &[Entry]) {
    let entries: Vec<&Entry> = entries.iter().filter(|e| is_id(&e.id)).collect();
    let share = home.join(".local/share");

    let contracts = entries.iter().enumerate().map(|(n, e)| {
        let name = format!("homeflight-to-{}.contract", n + 1);
        (name, contract(e))
    });
    sync(&share.join("contractor"), contracts.collect(), 0o644);

    if share.join("nautilus").is_dir() {
        let scripts = entries.iter().map(|e| {
            let send = format!("exec homeflight send --to {} ", e.id);
            let script = SCRIPT.replace("exec homeflight send ", &send);
            (e.label.clone(), script)
        });
        let dir = share.join("nautilus/scripts/Homeflight");
        sync(&dir, scripts.collect(), 0o755);
    }

    if share.join("kio").is_dir() {
        dolphin(&share.join("kio/servicemenus"), &entries);
    }
}

#[cfg(target_os = "linux")]
fn contract(e: &Entry) -> String {
    let Entry { id, label } = e;
    let name = |lang| texts::fill(lang, "menu.send_to", &[("name", label)]);
    let mut names = format!("Name={}\n", name("en"));
    for lang in ["es", "gl", "fr", "de", "pt", "it"] {
        // Writing into a `String` cannot fail.
        let _ = writeln!(names, "Name[{lang}]={}", name(lang));
    }
    format!(
        "{MARKER}\n[Contractor Entry]\n{names}\
         MimeType=!inode;\nTryExec=homeflight\n\
         Exec=homeflight send --to {id} %F\n"
    )
}

#[cfg(target_os = "linux")]
/// The one file of Dolphin; its fixed name says it is ours.
fn dolphin(dir: &Path, entries: &[&Entry]) {
    let path = dir.join("homeflight-to.desktop");
    if entries.is_empty() {
        let _ = fs::remove_file(path);
        return;
    }
    let mut names = String::new();
    let mut actions = String::new();
    for (n, Entry { id, label }) in entries.iter().enumerate() {
        let n = n + 1;
        // Writing into a `String` cannot fail.
        let _ = write!(names, "to{n};");
        let _ = write!(
            actions,
            "\n[Desktop Action to{n}]\nName={label}\nExec=homeflight send --to {id} %F\n"
        );
    }
    let menu = format!(
        "{MARKER}\n[Desktop Entry]\nType=Service\nX-KDE-ServiceTypes=KonqPopupMenu/Plugin\n\
         MimeType=all/allfiles;\nX-KDE-Submenu=Homeflight\nTryExec=homeflight\nActions={names}\n{actions}"
    );
    // Plasma only takes a user's service menu that is executable.
    put(&path, &menu, 0o755);
}

#[cfg(target_os = "linux")]
/// Writes the `wanted` files into `dir` and deletes the others that carry the marker. A file
/// without it is never touched.
fn sync(dir: &Path, wanted: Vec<(String, String)>, mode: u32) {
    for found in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = found.file_name();
        let kept = wanted.iter().any(|(wanted, _)| *wanted.as_str() == name);
        if !kept && is_ours(&found.path()) {
            let _ = fs::remove_file(found.path());
        }
    }
    for (name, content) in wanted {
        let path = dir.join(name);
        if !path.exists() || is_ours(&path) {
            put(&path, &content, mode);
        }
    }
}

#[cfg(target_os = "linux")]
/// The marker is the first line, or the second after a shebang.
fn is_ours(path: &Path) -> bool {
    fs::read_to_string(path).is_ok_and(|text| text.lines().take(2).any(|line| line == MARKER))
}

#[cfg(target_os = "linux")]
fn put(path: &Path, content: &str, mode: u32) {
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    if fs::write(path, content).is_ok() {
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
    }
}
