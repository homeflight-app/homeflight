//! A crash between the link of a file and what remembers it.
#![allow(clippy::unwrap_used)]

/// The one that was there keeps its name, and the row says which is the new one.
#[test]
fn a_copy_cut_at_its_link_is_told_by_its_own_name() {
    let tmp = tempfile::TempDir::new().unwrap();
    let (dir, id, names) = (tmp.path(), [3; 16], ["a.txt".to_owned()]);
    std::fs::write(dir.join("a.txt"), b"mine").unwrap();
    drop(super::Partial::new(dir, id, names.to_vec()).unwrap());
    let partial = dir.join(super::PARTIAL_DIR);
    let partial = partial.join(format!("{}-0.partial", hex::encode(id)));
    std::fs::hard_link(&partial, dir.join("a (2).txt")).unwrap();
    let recovery = super::Partial::recovery(dir, id, &names).unwrap().unwrap();
    assert_eq!(recovery.finish().unwrap(), [dir.join("a (2).txt")]);
    assert!(!partial.exists());
}

/// Cut a moment later, only its own name is left.
#[test]
fn a_copy_cut_after_its_partial_went_is_told_by_its_own_name() {
    let tmp = tempfile::TempDir::new().unwrap();
    let (dir, names) = (tmp.path(), ["a.txt".to_owned()]);
    for name in ["a.txt", "a (2).txt"] {
        std::fs::write(dir.join(name), b"x").unwrap();
    }
    let recovery = super::Partial::recovery(dir, [3; 16], &names).unwrap();
    assert_eq!(recovery.unwrap().finish().unwrap(), [dir.join("a (2).txt")]);
}
