//! `parked`: the disk record of a transfer that is paused, killed or between runs.
//!
//! Next to its partial files, a transfer keeps `<tid>.head` (object 0 as received) and `<tid>.next` (how
//! many chunks were committed). `<tid>.next` goes to a temporary file and is renamed after the partial
//! files it covers were synced, so a crash leaves an older committed count, never a newer one.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use hf_proto::common::Id16;

use crate::error::Error;
use crate::fsx::{
    create_private_dir_all, hidden_options, private_options, replace, sync_dir, sync_file,
};
use crate::partial::PARTIAL_DIR;

/// A parked transfer with no progress for this long is removed, once it was seen so for as long again.
pub const MAX_AGE: Duration = Duration::from_hours(24);

/// How long both sides keep a transfer that found no space: here it is deleted after [`MAX_AGE`] twice, and
/// its sender keeps what it sealed as long, so that whoever is back last still finds the other's half.
pub(crate) const KEPT_FULL: Duration = MAX_AGE.saturating_mul(2);

/// The most transfers with files on disk, in memory or parked.
pub const MAX_PARKED: usize = 32;

fn staging(dir: &Path) -> PathBuf {
    dir.join(PARTIAL_DIR)
}

fn head_path(dir: &Path, tid: &Id16) -> PathBuf {
    staging(dir).join(format!("{}.head", hex::encode(tid)))
}

fn next_path(dir: &Path, tid: &Id16) -> PathBuf {
    staging(dir).join(format!("{}.next", hex::encode(tid)))
}

fn full_path(dir: &Path, tid: &Id16) -> PathBuf {
    staging(dir).join(format!("{}.full", hex::encode(tid)))
}

fn ensure_staging(dir: &Path) -> Result<PathBuf, Error> {
    let staging = staging(dir);
    create_private_dir_all(&staging)?;
    Ok(staging)
}

pub(crate) fn write_atomic(
    staging: &Path,
    target: &str,
    tmp: &str,
    bytes: &[u8],
) -> Result<(), Error> {
    let tmp_path = staging.join(tmp);
    let result = (|| -> std::io::Result<()> {
        let mut file = hidden_options()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp_path)?;
        file.write_all(bytes)?;
        sync_file(&file)?;
        replace(&tmp_path, &staging.join(target))?;
        sync_dir(staging)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp_path);
    }
    result.map_err(Error::from)
}

/// Writes `<tid>.head` and `<tid>.next` (zero chunks committed) for a transfer just accepted.
///
/// # Errors
/// `Io` when the folder or a file cannot be written.
pub fn create(dir: &Path, tid: &Id16, head: &[u8]) -> Result<(), Error> {
    let staging = ensure_staging(dir)?;
    let hex = hex::encode(tid);
    write_atomic(
        &staging,
        &format!("{hex}.head"),
        &format!("{hex}.head.tmp"),
        head,
    )?;
    if let Err(e) = write_atomic(
        &staging,
        &format!("{hex}.next"),
        &format!("{hex}.next.tmp"),
        b"0",
    ) {
        let _ = std::fs::remove_file(staging.join(format!("{hex}.head")));
        return Err(e);
    }
    Ok(())
}

/// Writes the committed chunk count to a temporary file and renames it over `<tid>.next`.
///
/// # Errors
/// `Io` when the folder or the file cannot be written.
pub fn write_next(dir: &Path, tid: &Id16, done: u64) -> Result<(), Error> {
    let staging = ensure_staging(dir)?;
    let hex = hex::encode(tid);
    write_atomic(
        &staging,
        &format!("{hex}.next"),
        &format!("{hex}.next.tmp"),
        done.to_string().as_bytes(),
    )
}

/// Object 0 of a parked transfer, if its head is there.
///
/// # Errors
/// `Io` when the head cannot be read.
pub fn read_head(dir: &Path, tid: &Id16) -> Result<Option<Vec<u8>>, Error> {
    match std::fs::read(head_path(dir, tid)) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Committed chunk count of a parked transfer, if `<tid>.next` is there.
///
/// # Errors
/// `Io` when it cannot be read; `Proto(Rejected)` when it is not a number.
pub fn read_next(dir: &Path, tid: &Id16) -> Result<Option<u64>, Error> {
    match std::fs::read_to_string(next_path(dir, tid)) {
        Ok(text) => text
            .trim()
            .parse::<u64>()
            .map(Some)
            .map_err(|_| Error::Proto(hf_proto::Error::Rejected)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Notes in `<tid>.full` whether the transfer found no space, so that a later round asks its sender for the
/// rest: that one waits to be asked. Without the note, on a disk that has not even room for it, it is asked
/// once.
pub(crate) fn set_full(dir: &Path, tid: &Id16, full: bool) {
    let path = full_path(dir, tid);
    let _ = if full {
        let mut options = private_options();
        let file = options.write(true).create(true).truncate(true).open(path);
        file.map(drop)
    } else {
        std::fs::remove_file(path)
    };
}

/// Whether [`set_full`] noted it.
pub(crate) fn is_full(dir: &Path, tid: &Id16) -> bool {
    full_path(dir, tid).exists()
}

/// True when `<tid>.head` is on disk.
#[must_use]
pub fn exists(dir: &Path, tid: &Id16) -> bool {
    head_path(dir, tid).is_file()
}

/// How many transfers have their head on disk.
#[must_use]
pub fn count(dir: &Path) -> usize {
    list(dir).len()
}

/// The transfer ids with a `<tid>.head` file.
#[must_use]
pub fn list(dir: &Path) -> Vec<Id16> {
    let Ok(entries) = std::fs::read_dir(staging(dir)) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| parse_head(&entry.file_name().to_string_lossy()))
        .collect()
}

fn parse_head(name: &str) -> Option<Id16> {
    let bytes = hex::decode(name.strip_suffix(".head")?).ok()?;
    if bytes.len() != 16 {
        return None;
    }
    let mut tid = [0u8; 16];
    tid.copy_from_slice(&bytes);
    Some(tid)
}

/// Deletes every file of a transfer and the partial folder when nothing else is in it.
pub fn delete(dir: &Path, tid: &Id16) {
    let staging = staging(dir);
    let hex = hex::encode(tid);
    for name in [
        format!("{hex}.head"),
        format!("{hex}.next"),
        format!("{hex}.head.tmp"),
        format!("{hex}.next.tmp"),
        format!("{hex}.stale"),
        format!("{hex}.full"),
    ] {
        let _ = std::fs::remove_file(staging.join(name));
    }
    if let Ok(entries) = std::fs::read_dir(&staging) {
        let prefix = format!("{hex}-");
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if name.starts_with(&prefix) && name.ends_with(".partial") {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    let _ = std::fs::remove_dir(&staging);
}

/// [`delete`] after a transfer finished, unless a file could not be given its name (`Io`): then its partial
/// files stay and a later start tries again.
pub(crate) fn delete_finished<T>(dir: &Path, tid: &Id16, result: &Result<T, Error>) {
    if !matches!(result, Err(Error::Io(_))) {
        delete(dir, tid);
    }
}

/// Whether `since` is [`MAX_AGE`] or more before `wall`.
fn is_old(since: SystemTime, wall: SystemTime) -> bool {
    wall.duration_since(since).is_ok_and(|age| age >= MAX_AGE)
}

/// Whether the transfer `hex` makes no progress and was already seen so [`MAX_AGE`] ago. The mark of the
/// first time is `<tid>.stale`: a clock that jumps a day ahead only makes that mark.
fn is_stale(staging: &Path, hex: &str, wall: SystemTime) -> bool {
    let mark = staging.join(format!("{hex}.stale"));
    let active = last_activity(staging, hex);
    if !is_old(active, wall) {
        let _ = std::fs::remove_file(mark);
        return false;
    }
    let seen = std::fs::metadata(&mark).and_then(|m| m.modified());
    // One before the last progress is of another time, and one ahead of the clock of a clock that jumped.
    if let Ok(seen) = seen
        && (active..=wall).contains(&seen)
    {
        return is_old(seen, wall);
    }
    let mut options = private_options();
    let marked = options.write(true).create(true).truncate(false).open(mark);
    let _ = marked.and_then(|file| file.set_modified(wall));
    false
}

/// Removes transfers that are stale ([`MAX_AGE`]) and orphan `.partial` files of that age.
#[must_use]
pub fn remove_stale(dir: &Path, wall: SystemTime) -> usize {
    let staging = staging(dir);
    let tids = list(dir);
    let mut removed = 0;
    for tid in &tids {
        if is_stale(&staging, &hex::encode(tid), wall) {
            delete(dir, tid);
            removed += 1;
        }
    }
    remove_orphan_partials(&staging, &tids, wall);
    removed
}

/// The newest modification time of a transfer's `<tid>.next` and `<tid>.head`.
fn last_activity(staging: &Path, hex: &str) -> SystemTime {
    let modified = |ext: &str| {
        std::fs::metadata(staging.join(format!("{hex}.{ext}")))
            .and_then(|m| m.modified())
            .ok()
    };
    match (modified("next"), modified("head")) {
        (Some(next), Some(head)) => next.max(head),
        (Some(next), None) => next,
        (None, Some(head)) => head,
        (None, None) => SystemTime::UNIX_EPOCH,
    }
}

fn remove_orphan_partials(staging: &Path, tids: &[Id16], wall: SystemTime) {
    let Ok(entries) = std::fs::read_dir(staging) else {
        return;
    };
    let prefixes: Vec<String> = tids
        .iter()
        .map(|tid| format!("{}-", hex::encode(tid)))
        .collect();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name.ends_with(".partial") || prefixes.iter().any(|p| name.starts_with(p)) {
            continue;
        }
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .is_some_and(|changed| is_old(changed, wall));
        if old {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    let _ = std::fs::remove_dir(staging);
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
