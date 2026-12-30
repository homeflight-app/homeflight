//! The command line: `homeflight send [--to <id>] <PATH>...` passes files to a destination or
//! to the Send screen.

use std::collections::HashSet;
use std::path::Path;

/// What `send` asks for.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Send {
    /// The destination of `--to`, only when it has the shape of an id.
    pub to: Option<String>,
    /// The absolute paths of the files and folders, each once. One whose name is not text is here as a path
    /// that cannot be read.
    pub files: Vec<String>,
}

/// Reads `send`; `args[0]` is the program.
///
/// Relative paths start at `cwd`. Files are never opened, and any other argument is ignored.
#[must_use]
pub fn parse_send(args: &[String], cwd: &Path) -> Send {
    if args.get(1).map(String::as_str) != Some("send") {
        return Send::default();
    }
    let mut paths = &args[2..];
    let mut to = None;
    if let [flag, id, rest @ ..] = paths
        && flag == "--to"
    {
        to = Some(id.clone()).filter(|id| is_id(id));
        paths = rest;
    }
    let mut seen = HashSet::new();
    let files = paths
        .iter()
        .map(|arg| cwd.join(arg))
        .map(|path| (path.is_file() || path.is_dir(), path))
        .map(|(there, path)| (there, path.to_string_lossy().into_owned()))
        // A folder is kept so that it can be refused out loud; so is a name that is not text, of which
        // only this is left: sending the rest would drop it without a word.
        .filter(|(there, path)| *there || path.contains(char::REPLACEMENT_CHARACTER))
        .map(|(_, path)| path)
        .filter(|path| seen.insert(path.clone()))
        .collect();
    Send { to, files }
}

/// Whether `id` has the shape of a destination id: hexadecimal, or two such parts around one `/`.
#[must_use]
pub fn is_id(id: &str) -> bool {
    let hex = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_hexdigit());
    match id.split_once('/') {
        Some((device, folder)) => hex(device) && hex(folder),
        None => hex(id),
    }
}
