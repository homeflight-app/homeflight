//! Deleting stored sends that are too old, expired, or were cut off before their head was stored.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, UNIX_EPOCH};

use super::{OUTGOING_DIR, RECORD, Record, Stage};
use crate::state::Home;

/// Transfers stored for longer than this are deleted when `send` starts.
const MAX_AGE: u64 = 7 * 24 * 3600;

/// A `Sealing` transfer older than this was cut off before its head was stored.
const SEALING_AGE: u64 = 3600;

/// The folders of the transfers this process is storing now: a big one takes hours, or the computer sleeps
/// meanwhile.
static STORING: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

fn storing() -> MutexGuard<'static, Vec<PathBuf>> {
    STORING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Keeps [`prune`] off a transfer folder for as long as it lives.
pub(super) struct Storing(PathBuf);

impl Storing {
    pub(super) fn new(dir: &Path) -> Self {
        storing().push(dir.to_owned());
        Storing(dir.to_owned())
    }
}

impl Drop for Storing {
    fn drop(&mut self) {
        let mut all = storing();
        if let Some(at) = all.iter().position(|dir| *dir == self.0) {
            all.swap_remove(at);
        }
    }
}

/// Whether nothing was made in `dir` for [`SEALING_AGE`]: its record is written right after it is made.
fn abandoned(dir: &Path, now: u64) -> bool {
    let changed = fs::metadata(dir).and_then(|m| m.modified());
    let limit = UNIX_EPOCH + Duration::from_secs(now.saturating_sub(SEALING_AGE));
    changed.is_ok_and(|changed| changed < limit)
}

/// Deletes stored transfers older than 7 days, expired ones, and `Sealing` ones and folders without a
/// record older than an hour, unless this process is storing them; a record that does not read is left alone.
pub(crate) fn prune(home: &Home, now: u64) {
    let root = home.dir.join(OUTGOING_DIR);
    let Ok(entries) = fs::read_dir(&root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() || storing().contains(&path) {
            continue;
        }
        let text = match fs::read_to_string(path.join(RECORD)) {
            Ok(text) => text,
            Err(e) => {
                if e.kind() == ErrorKind::NotFound && abandoned(&path, now) {
                    let _ = fs::remove_dir_all(&path);
                }
                continue;
            }
        };
        let Ok(record) = serde_json::from_str::<Record>(&text) else {
            continue;
        };
        let age = now.saturating_sub(record.created);
        let stuck = record.state == Stage::Sealing && age > SEALING_AGE;
        if now > record.expires || age > MAX_AGE || stuck {
            let _ = fs::remove_dir_all(&path);
        }
    }
}
