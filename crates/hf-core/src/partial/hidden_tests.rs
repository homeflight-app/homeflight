use std::os::windows::fs::MetadataExt;
use std::path::Path;

use super::{PARTIAL_DIR, Partial};
use crate::fsx::HIDDEN;

/// On Windows a dot hides nothing: Downloads showed the pieces while a file arrived.
#[test]
fn what_is_half_here_is_hidden_and_the_file_is_not() {
    let hidden = |path: &Path| {
        let attributes = std::fs::metadata(path).unwrap().file_attributes();
        attributes & HIDDEN != 0
    };
    let tmp = tempfile::TempDir::new().unwrap();
    let (dir, id) = (tmp.path(), [0; 16]);
    std::fs::write(dir.join("a.txt"), b"mine").unwrap();
    let partial = Partial::new(dir, id, vec!["a.txt".to_owned()]).unwrap();
    crate::parked::create(dir, &id, b"head").unwrap();
    // Written again over a hidden one.
    crate::parked::write_next(dir, &id, 1).unwrap();
    let pieces = std::fs::read_dir(dir.join(PARTIAL_DIR)).unwrap();
    let pieces: Vec<_> = pieces.map(|entry| entry.unwrap().path()).collect();
    assert_eq!(pieces.len(), 3, "{pieces:?}");
    assert!(pieces.iter().all(|piece| hidden(piece)), "{pieces:?}");
    // The first name is taken, so the move is tried twice.
    let done = partial.finish().unwrap();
    assert_eq!(done, [dir.join("a (2).txt")]);
    assert!(!hidden(&done[0]));
}
