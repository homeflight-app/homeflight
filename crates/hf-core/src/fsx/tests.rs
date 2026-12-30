//! Moving a file where nothing links.

use super::*;

#[test]
fn without_hard_links_the_file_is_moved_and_nothing_is_replaced() {
    NO_HARD_LINKS.set(true);
    let tmp = tempfile::TempDir::new().unwrap();
    let [from, taken, free] = ["from", "taken", "free"].map(|n| tmp.path().join(n));
    fs::write(&from, b"new").unwrap();
    fs::write(&taken, b"old").unwrap();
    assert!(!link_no_replace(&from, &taken).unwrap());
    assert_eq!(fs::read(&taken).unwrap(), b"old");
    assert!(link_no_replace(&from, &free).unwrap());
    assert!(!from.exists());
    assert_eq!(fs::read(&free).unwrap(), b"new");
    NO_HARD_LINKS.set(false);
}

/// FAT on a Mac: no hard links, and no move that refuses to replace.
#[test]
fn without_a_safe_move_the_name_is_claimed_and_nothing_is_replaced() {
    NO_HARD_LINKS.set(true);
    NO_MOVES.set(true);
    let tmp = tempfile::TempDir::new().unwrap();
    let [from, taken, empty, free] = ["from", "taken", "empty", "free"].map(|n| tmp.path().join(n));
    fs::write(&from, b"new").unwrap();
    fs::write(&taken, b"old").unwrap();
    fs::write(&empty, b"").unwrap();
    assert!(!link_no_replace(&from, &taken).unwrap());
    assert!(!link_no_replace(&from, &empty).unwrap());
    assert_eq!(fs::read(&taken).unwrap(), b"old");
    assert!(link_no_replace(&from, &free).unwrap());
    assert_eq!(fs::read(&free).unwrap(), b"new");
    // Nothing else is left: no copy and no note.
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 3);
    NO_HARD_LINKS.set(false);
    NO_MOVES.set(false);
}
