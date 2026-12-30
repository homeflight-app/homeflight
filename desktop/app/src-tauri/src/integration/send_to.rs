//! Windows: the shortcuts of the Explorer's "Send to" folder. `Homeflight.lnk` opens the window
//! to choose; `Homeflight - <label>.lnk` sends to one destination.

use std::fs;
use std::io;
use std::path::Path;

use crate::cli::is_id;
use crate::menus::Entry;

/// The shortcut that opens the window to choose.
pub const MAIN: &str = "Homeflight.lnk";
/// What the name of each destination's shortcut starts with.
const PREFIX: &str = "Homeflight - ";

/// A shortcut to write.
#[derive(Debug, PartialEq, Eq)]
pub struct Shortcut {
    /// Its file name in the folder.
    pub file: String,
    /// What the app gets before the selected paths; nothing in it comes from a label.
    pub arguments: String,
}

/// One shortcut for each destination, with a file name Windows takes and no two alike.
#[must_use]
pub fn shortcuts(entries: &[Entry]) -> Vec<Shortcut> {
    let mut all: Vec<Shortcut> = Vec::new();
    for Entry { id, label } in entries.iter().filter(|e| is_id(&e.id)) {
        let clean: String = label
            .chars()
            .filter(|c| !c.is_control() && !"<>:\"/\\|?*".contains(*c))
            .collect();
        let clean = clean.trim();
        let mut file = format!("{PREFIX}{clean}.lnk");
        let mut n = 1;
        while all.iter().any(|s| same_name(&s.file, &file)) {
            n += 1;
            file = format!("{PREFIX}{clean} ({n}).lnk");
        }
        let arguments = format!("send --to {id}");
        all.push(Shortcut { file, arguments });
    }
    all
}

/// Windows does not tell upper from lower case in file names.
fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// The file name of the target and the arguments of a `.lnk` (MS-SHLLINK); `None` when the bytes
/// are not a shortcut with a relative path, which every shortcut of ours has.
#[must_use]
pub fn read(lnk: &[u8]) -> Option<(String, String)> {
    let number = |at: usize, len: usize| {
        let bytes = lnk.get(at..at.checked_add(len)?)?;
        let add = |n: usize, b: &u8| (n << 8) | usize::from(*b);
        Some(bytes.iter().rev().fold(0, add))
    };
    if number(0, 4)? != 0x4c {
        return None;
    }
    let flags = number(0x14, 4)?;
    let mut at = 0x4c;
    if flags & 0x01 != 0 {
        at += 2 + number(at, 2)?;
    }
    if flags & 0x02 != 0 {
        at = at.checked_add(number(at, 4)?)?;
    }
    let wide = flags & 0x80 != 0;
    // Name, relative path, working directory and arguments, in this order.
    let mut strings = [0x04, 0x08, 0x10, 0x20].map(|flag| {
        if flags & flag == 0 {
            return None;
        }
        let len = number(at, 2)? * if wide { 2 } else { 1 };
        let bytes = lnk.get(at + 2..at + 2 + len)?;
        at += 2 + len;
        Some(if wide {
            let units = bytes.chunks_exact(2);
            let units: Vec<u16> = units.map(|u| u16::from_le_bytes([u[0], u[1]])).collect();
            String::from_utf16_lossy(&units)
        } else {
            bytes.iter().map(|b| char::from(*b)).collect()
        })
    });
    let relative = strings[1].take()?;
    let target = relative.rsplit(['\\', '/']).next()?.to_owned();
    Some((target, strings[3].take().unwrap_or_default()))
}

/// Whether the file is missing, or a shortcut to an executable named `exe`.
fn may_write(path: &Path, exe: &str) -> bool {
    match fs::symlink_metadata(path) {
        Err(error) => error.kind() == io::ErrorKind::NotFound,
        Ok(_) => is_ours(path, exe),
    }
}

fn is_ours(path: &Path, exe: &str) -> bool {
    let target = fs::read(path).ok().and_then(|lnk| read(&lnk));
    target.is_some_and(|(target, _)| same_name(&target, exe))
}

/// Makes our shortcuts in `dir` say `wanted`, writing each with `put`. A shortcut to another
/// program is never touched. `None` means the destinations are not known: theirs stay.
pub fn sync(
    dir: &Path,
    exe: &str,
    wanted: Option<&[Shortcut]>,
    put: impl Fn(&Path, &str) -> io::Result<()>,
) {
    // There is nobody to tell when one cannot be written; sending from the app still works.
    let write = |file: &str, arguments: &str| {
        let path = dir.join(file);
        if may_write(&path, exe) {
            let _ = put(&path, arguments);
        }
    };
    write(MAIN, "send");
    let Some(wanted) = wanted else {
        return;
    };
    for found in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = found.file_name().to_string_lossy().to_lowercase();
        let of_a_destination = name.starts_with(&PREFIX.to_lowercase())
            && Path::new(&name).extension() == Some("lnk".as_ref());
        let kept = wanted.iter().any(|s| same_name(&s.file, &name));
        if of_a_destination && !kept && is_ours(&found.path(), exe) {
            let _ = fs::remove_file(found.path());
        }
    }
    for Shortcut { file, arguments } in wanted {
        write(file, arguments);
    }
}
