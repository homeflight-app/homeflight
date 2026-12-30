//! The Tauri commands: what `src/lib/api/tauri.ts` invokes.

pub mod arrival;
pub mod copied;
pub mod destinations;
pub mod device;
pub mod files;
pub mod pairing;
pub mod send;
pub mod settings;

use std::fs;
use std::io::ErrorKind;

use hf_core::Error;
use hf_core::vault::STATE_DAMAGED;
use serde::Serialize;

use crate::vault::{KEY_DAMAGED, KEY_MISSING, KEYRING_LOCKED, NO_KEYRING};

/// A failed command, as the screens receive it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CommandError {
    /// What the screens choose their sentence by.
    pub code: &'static str,
    /// The engine's own line, for diagnosis.
    pub message: String,
}

impl From<Error> for CommandError {
    fn from(error: Error) -> Self {
        let code = match &error {
            Error::Usage(text) if text == NO_KEYRING => "noKeyring",
            Error::Usage(text) if text == KEYRING_LOCKED => "keyringLocked",
            Error::Usage(text) if text == KEY_MISSING => "keyMissing",
            // The state too: its key may be another, and either way it does not open.
            Error::Usage(text) if text == KEY_DAMAGED || text == STATE_DAMAGED => "keyDamaged",
            Error::Usage(_) => "usage",
            Error::Io(e) if e.kind() == ErrorKind::StorageFull => "noSpace",
            Error::Io(_) => "io",
            Error::Json(_) => "json",
            Error::Newer => "newer",
            Error::Proto(_) => "proto",
            Error::Pair(_) => "pair",
            Error::Relay(_) if error.offline() => "offline",
            Error::Relay(_) => "relay",
            Error::Closed(_) => "closed",
            Error::QuotaToday { .. } => "quotaToday",
            Error::Tls(_) => "tls",
            Error::Ws(_) => "ws",
            Error::Iroh(_) => "iroh",
            Error::Already => "already",
            Error::Blocked(_) => "blocked",
            _ => "other",
        };
        CommandError {
            code,
            message: error.to_string(),
        }
    }
}

/// What the shell knows of a path before sending it.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PathInfo {
    /// The path asked about.
    pub path: String,
    /// The size of a file; 0 for a folder or a path that cannot be read.
    pub bytes: u64,
    /// It is a folder.
    pub is_dir: bool,
    /// A folder that is there, or a file that can be opened.
    pub readable: bool,
}

/// Looks at each path; of a file nothing is read. macOS tells what a refused folder holds, and only
/// refuses to open it.
#[tauri::command]
#[must_use]
pub async fn inspect_paths(paths: Vec<String>) -> Vec<PathInfo> {
    paths.into_iter().map(inspect).collect()
}

fn inspect(path: String) -> PathInfo {
    let found = fs::metadata(&path).ok();
    let is_dir = found.as_ref().is_some_and(fs::Metadata::is_dir);
    PathInfo {
        bytes: found
            .as_ref()
            .filter(|_| !is_dir)
            .map_or(0, fs::Metadata::len),
        is_dir,
        readable: found.is_some_and(|m| !m.is_file() || fs::File::open(&path).is_ok()),
        path,
    }
}
