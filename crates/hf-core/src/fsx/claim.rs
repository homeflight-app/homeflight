//! Giving a file its name where neither a hard link nor a move that refuses to replace can be used: on
//! Android, and in a folder whose file system has neither.
//!
//! The wanted name is claimed with an empty file, which is what keeps anything from being replaced, and
//! the file is then renamed over it. A crash between the two steps leaves that empty file, so before the
//! claim a note of the name goes next to `from`, as `<from>.claim.partial`: the next attempt to name
//! `from`, the resume of its transfer, removes the empty file and takes the name again. The note's name
//! makes `parked` delete it with the transfer's other files.

use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use super::{private_options, sync_dir, sync_file};

/// [`super::link_no_replace`] by claiming `to` and renaming `from` over it.
pub(super) fn claim_then_rename(from: &Path, to: &Path) -> io::Result<bool> {
    reclaim(from)?;
    // `rename` follows nothing: a link without a target takes its name too.
    if fs::symlink_metadata(to).is_ok() {
        return Ok(false);
    }
    if !claim(from, to)? {
        return Ok(false);
    }
    // Someone wrote under that name since: it is theirs.
    if !is_empty_file(to) {
        let _ = fs::remove_file(note_of(from));
        return Ok(false);
    }
    if let Err(e) = fs::rename(from, to) {
        reclaim(from)?;
        return Err(e);
    }
    // The file has its name: a note that stays is harmless, `from` being gone.
    let _ = fs::remove_file(note_of(from));
    Ok(true)
}

/// The first step: writes the note, durably, then makes the empty file; `false` when `to` is taken. The
/// file is not kept open: some shares do not rename over one that is.
pub(super) fn claim(from: &Path, to: &Path) -> io::Result<bool> {
    let note = note_of(from);
    let mut file = private_options()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&note)?;
    file.write_all(to.as_os_str().as_bytes())?;
    // A name has no NUL byte: one at the end says the note was written whole.
    file.write_all(&[0])?;
    sync_file(&file)?;
    if let Some(dir) = note.parent() {
        sync_dir(dir)?;
    }
    match private_options().write(true).create_new(true).open(to) {
        Ok(_) => Ok(true),
        Err(e) => {
            let _ = fs::remove_file(&note);
            if e.kind() == io::ErrorKind::AlreadyExists {
                Ok(false)
            } else {
                Err(e)
            }
        }
    }
}

/// Removes the empty file a crash left under the name noted for `from`, while `from` is still there.
pub(super) fn reclaim(from: &Path) -> io::Result<()> {
    let note = note_of(from);
    let bytes = match fs::read(&note) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if let Some(name) = bytes.strip_suffix(&[0])
        && fs::symlink_metadata(from).is_ok()
    {
        let to = Path::new(OsStr::from_bytes(name));
        if is_empty_file(to) {
            fs::remove_file(to)?;
        }
    }
    fs::remove_file(&note)
}

fn is_empty_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() == 0)
}

fn note_of(from: &Path) -> PathBuf {
    from.with_extension("claim.partial")
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::time::{Instant, SystemTime};

    use super::*;
    use crate::parked;
    use crate::partial::PARTIAL_DIR;
    use crate::partial::fixture::{Fixture, unix_now};
    use crate::replies::Received;
    use crate::transfers::Transfers;

    fn names_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_taken_name_is_never_replaced() {
        let tmp = tempfile::TempDir::new().unwrap();
        let [from, taken, empty, free] =
            ["from", "taken", "empty", "free"].map(|n| tmp.path().join(n));
        fs::write(&from, b"new").unwrap();
        fs::write(&taken, b"old").unwrap();
        fs::write(&empty, b"").unwrap();
        assert!(!claim_then_rename(&from, &taken).unwrap());
        assert!(!claim_then_rename(&from, &empty).unwrap());
        assert_eq!(fs::read(&taken).unwrap(), b"old");
        assert!(claim_then_rename(&from, &free).unwrap());
        assert_eq!(fs::read(&free).unwrap(), b"new");
        assert_eq!(names_in(tmp.path()), ["empty", "free", "taken"]);
    }

    #[test]
    fn a_failed_move_leaves_no_placeholder() {
        let tmp = tempfile::TempDir::new().unwrap();
        // A folder cannot be renamed over a file.
        let from = tmp.path().join("from");
        fs::create_dir(&from).unwrap();
        assert!(claim_then_rename(&from, &tmp.path().join("to")).is_err());
        assert_eq!(names_in(tmp.path()), ["from"]);
    }

    /// Only the empty file this home left behind goes: never one with bytes, never one a note cut short
    /// points at, never one that may be a received empty file (`from` gone).
    #[test]
    fn a_note_left_behind_takes_away_only_our_own_empty_file() {
        let tmp = tempfile::TempDir::new().unwrap();
        let [from, to] = ["from.partial", "to"].map(|n| tmp.path().join(n));
        let whole = [to.as_os_str().as_bytes(), &[0]].concat();
        let torn = to.as_os_str().as_bytes().to_vec();
        for (note, there, content, stays) in [
            (&whole, true, &b"theirs"[..], true),
            (&torn, true, &b""[..], true),
            (&whole, false, &b""[..], true),
            (&whole, true, &b""[..], false),
        ] {
            if there {
                fs::write(&from, b"new").unwrap();
            } else {
                let _ = fs::remove_file(&from);
            }
            fs::write(&to, content).unwrap();
            fs::write(note_of(&from), note).unwrap();
            reclaim(&from).unwrap();
            assert_eq!(to.exists(), stays, "{note:?} {there} {content:?}");
            assert!(!note_of(&from).exists());
        }
    }

    #[test]
    fn a_claim_of_a_taken_name_leaves_no_note() {
        let tmp = tempfile::TempDir::new().unwrap();
        let [from, to] = ["from.partial", "to"].map(|n| tmp.path().join(n));
        fs::write(&from, b"new").unwrap();
        fs::write(&to, b"old").unwrap();
        assert!(!claim(&from, &to).unwrap());
        assert_eq!(fs::read(&to).unwrap(), b"old");
        assert_eq!(names_in(tmp.path()), ["from.partial", "to"]);
    }

    /// A receiver that died between the claim and the rename, then started again: with no file moved yet,
    /// and with the first of two already at its name.
    #[test]
    fn a_crash_between_the_two_steps_ends_with_one_whole_file() {
        for (first_moved, android) in [(false, true), (true, true), (false, false), (true, false)] {
            // Else a file system with no other way.
            super::super::CLAIMS.set(android);
            super::super::NO_HARD_LINKS.set(true);
            super::super::NO_MOVES.set(true);
            let f = Fixture::new();
            let (tid, head, chunks) = f.sealed_many(&[("zero.txt", 3), ("one.txt", 3)], b"aaabbb");
            parked::create(&f.dir, &tid, &head).unwrap();
            parked::write_next(&f.dir, &tid, chunks.len() as u64).unwrap();
            let partials = [(0, b"aaa"), (1, b"bbb")].map(|(index, bytes)| {
                let name = format!("{}-{index}.partial", hex::encode(tid));
                let path = f.dir.join(PARTIAL_DIR).join(name);
                fs::write(&path, bytes).unwrap();
                path
            });
            let (cut, target) = if first_moved {
                assert!(claim_then_rename(&partials[0], &f.dir.join("zero.txt")).unwrap());
                (&partials[1], f.dir.join("one.txt"))
            } else {
                (&partials[0], f.dir.join("zero.txt"))
            };
            assert!(claim(cut, &target).unwrap());
            assert_eq!(fs::metadata(&target).unwrap().len(), 0);

            let home = f.dir.join("home");
            fs::create_dir(&home).unwrap();
            let mut t = Transfers::new(Received::open(&home, unix_now()).unwrap());
            let done = t
                .start(&f.ctx(), Instant::now(), SystemTime::now())
                .completed;

            let names = vec!["zero.txt".to_owned(), "one.txt".to_owned()];
            assert_eq!(done, vec![(names, 6)]);
            assert_eq!(names_in(&f.dir), ["home", "one.txt", "zero.txt"]);
            assert_eq!(fs::read(f.dir.join("zero.txt")).unwrap(), b"aaa");
            assert_eq!(fs::read(f.dir.join("one.txt")).unwrap(), b"bbb");
            super::super::CLAIMS.set(false);
            super::super::NO_HARD_LINKS.set(false);
            super::super::NO_MOVES.set(false);
        }
    }
}
