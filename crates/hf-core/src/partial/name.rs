//! What a name from another device becomes before it is a file name here: the same on every system,
//! because a folder may be on a shared disk.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use hf_note::flags;

use crate::error::Error;

/// The most bytes of a file name. A character never takes more UTF-16 units than UTF-8 bytes, so this
/// also keeps a name within Windows' 255 units.
const MAX: usize = 255;

/// `name` as one file name that is safe everywhere, without its direction and invisible characters nor its runs
/// of spaces, or `None` when it must be refused: a path, a control character, or nothing left. A leading dot gets
/// a `_` before it, so nothing hidden is ever created.
#[must_use]
pub fn sanitise(name: &str) -> Option<String> {
    let name = visible(name);
    let nothing = name.trim_matches(['.', ' ']).is_empty();
    if nothing || name.contains(['/', '\\']) || name.chars().any(char::is_control) {
        return None;
    }
    let mut out = defuse(&name.replace(['<', '>', ':', '"', '|', '?', '*'], "_"));
    if out.len() > MAX {
        // One byte is left for the `_` of a device name the cut may uncover. It may also cut a flag.
        out = defuse(&visible(&shorten(&out, MAX - 1)));
    }
    Some(out).filter(|out| !out.is_empty())
}

/// `name` without what [`invisible`] says nor the tags of no flag, and each run of spaces, which pushes the ending
/// out of sight, as one.
pub(crate) fn visible(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::with_capacity(name.len());
    let mut spaces = 0;
    for c in flags(&chars).into_iter().filter(|&c| !invisible(c)) {
        // A control character is no space here: it has the name refused.
        let space = (c.is_whitespace() && !c.is_control()) || c == '\u{2800}';
        spaces = if space { spaces + 1 } else { 0 };
        if spaces == 2 {
            out.pop();
            out.push(' ');
        }
        if spaces < 2 {
            out.push(c);
        }
    }
    out
}

/// The characters that show nothing or reorder what is shown, such as U+202E, which makes `gpj.exe` read
/// as a photo. The joiners U+200C and U+200D stay: emoji and several scripts need them.
fn invisible(c: char) -> bool {
    matches!(c,
        '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{180e}' | '\u{200b}' | '\u{200e}' | '\u{200f}'
        | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
        | '\u{3164}' | '\u{ffa0}' | '\u{fff9}'..='\u{fffb}')
}

/// Drops trailing dots and spaces, puts `_` before a leading dot and after a Windows device name, which is what
/// comes before the first dot (`CON.tar.gz`), and has no braces in the ending: Windows opens a folder called
/// `a.{21EC2020-…}` as what that number is, and hides the number.
fn defuse(name: &str) -> String {
    let mut out = name.trim_end_matches(['.', ' ']).to_owned();
    if out.starts_with('.') {
        out.insert(0, '_');
    }
    if let Some(dot) = out.rfind('.') {
        let ending = out.split_off(dot);
        out.push_str(&ending.replace(['{', '}'], "_"));
    }
    let stem = out.split('.').next().unwrap_or_default();
    let stem = stem.trim_end_matches(' ');
    if is_device(stem) {
        out.insert(stem.len(), '_');
    }
    out
}

/// `CON`, `PRN`, `AUX`, `NUL`, `CONIN$`, `CONOUT$`, `COM1`..`COM9` and `LPT1`..`LPT9`, ignoring case; Windows also reads the
/// superscripts ¹²³ as digits.
fn is_device(stem: &str) -> bool {
    let stem = stem.to_ascii_uppercase();
    let port = stem.strip_prefix("COM").or(stem.strip_prefix("LPT"));
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || port.is_some_and(|n| n.chars().count() == 1 && "123456789¹²³".contains(n))
}

/// `name` in at most `max` bytes, keeping its extension when something of the stem fits before it.
fn shorten(name: &str, max: usize) -> String {
    if let (stem, Some(ext)) = split(name) {
        let kept = prefix(stem, max.saturating_sub(ext.len() + 1));
        if !kept.is_empty() {
            return format!("{kept}.{ext}");
        }
    }
    prefix(name, max).to_owned()
}

/// The longest start of `text` in at most `max` bytes.
fn prefix(text: &str, max: usize) -> &str {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// The names a transfer's files are saved under, in the manifest's order: each one sanitised, and told
/// apart from the earlier ones that are equal to it ignoring case. The same list always gives the same
/// names, so a resumed transfer finds them again.
///
/// # Errors
/// `Usage` for a name that [`sanitise`] refuses.
pub(super) fn names_for(names: Vec<String>) -> Result<Vec<String>, Error> {
    let refused = |name: &str| Error::Usage(format!("invalid file name: {name:?}"));
    let mut taken = HashSet::new();
    // Where each kind of copy goes on from: thousands of equal names must not each count from 2 again.
    let mut next = HashMap::new();
    let mut out = Vec::with_capacity(names.len());
    for name in names {
        let clean = sanitise(&name).ok_or_else(|| refused(&name))?;
        let mut free = clean.clone();
        if !taken.insert(free.to_lowercase()) {
            let (stem, ext) = split(&clean);
            let copy = |n| copy_name(stem, ext, n).ok_or_else(|| refused(&name));
            let n = next.entry(copy(2)?.to_lowercase()).or_insert(2);
            loop {
                free = copy(*n)?;
                *n += 1;
                if taken.insert(free.to_lowercase()) {
                    break;
                }
            }
        }
        out.push(free);
    }
    Ok(out)
}

/// The sanitised `stem (n).ext`; cutting a very long one can leave a trailing space.
pub(super) fn copy_name(stem: &str, ext: Option<&str>, n: u64) -> Option<String> {
    sanitise(&unique_name(stem, ext, n))
}

/// `stem (n).ext` (or `stem (n)`), cutting the stem at a character boundary so it fits in 255 bytes.
pub(crate) fn unique_name(stem: &str, ext: Option<&str>, n: u64) -> String {
    let suffix = match ext {
        Some(ext) => format!(" ({n}).{ext}"),
        None => format!(" ({n})"),
    };
    let suffix = prefix(&suffix, MAX);
    format!("{}{suffix}", prefix(stem, MAX - suffix.len()))
}

/// The stem and extension of a name (`a.txt` → `a`, `txt`; `a` → `a`, none).
pub(crate) fn split(name: &str) -> (&str, Option<&str>) {
    let path = Path::new(name);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or(name);
    (stem, path.extension().and_then(|e| e.to_str()))
}
