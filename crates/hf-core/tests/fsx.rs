//! The file-system helpers and the home lock, through the public interface.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;

use hf_core::fsx::link_no_replace;
use hf_core::lock::Lock;

#[cfg(unix)] // Only Unix has 0600 mode bits; Windows inherits the profile's access list.
#[test]
fn private_files_are_0600_on_unix() {
    use hf_core::fsx::private_options;
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::TempDir::new().unwrap();
    let path = tmp.path().join("secret");
    private_options()
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap();
    let mode = fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn link_no_replace_refuses_an_existing_target() {
    let tmp = tempfile::TempDir::new().unwrap();
    let (from, to) = (tmp.path().join("from"), tmp.path().join("to"));
    fs::write(&from, b"new").unwrap();
    fs::write(&to, b"old").unwrap();
    assert!(!link_no_replace(&from, &to).unwrap());
    assert_eq!(fs::read(&from).unwrap(), b"new");
    assert_eq!(fs::read(&to).unwrap(), b"old");
}

#[test]
fn link_no_replace_links_a_new_one() {
    let tmp = tempfile::TempDir::new().unwrap();
    let (from, to) = (tmp.path().join("from"), tmp.path().join("to"));
    fs::write(&from, b"new").unwrap();
    assert!(link_no_replace(&from, &to).unwrap());
    assert!(!from.exists());
    assert_eq!(fs::read(&to).unwrap(), b"new");
}

/// Windows takes paths over 260 characters only with a prefix that the move has to add itself.
#[test]
fn link_no_replace_works_past_260_characters() {
    let tmp = tempfile::TempDir::new().unwrap();
    let dir = tmp.path().join("d".repeat(150)).join("e".repeat(150));
    fs::create_dir_all(&dir).unwrap();
    let (from, to) = (dir.join("from"), dir.join("to"));
    fs::write(&from, b"new").unwrap();
    assert!(link_no_replace(&from, &to).unwrap());
    assert_eq!(fs::read(&to).unwrap(), b"new");
}

/// A lock file left behind by a process that is gone holds no lock: the system dropped it.
#[test]
fn a_stale_lock_is_taken_over() {
    let tmp = tempfile::TempDir::new().unwrap();
    fs::write(tmp.path().join("lock"), b"12345").unwrap();
    Lock::take(tmp.path()).unwrap();
}
