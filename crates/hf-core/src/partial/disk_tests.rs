//! What the partial files do when the disk, or what lies in the folder, does not go along.

#![allow(clippy::unwrap_used)]

use std::fs;

use hf_crypto::envelope::ChunkSink;
use hf_proto::Error as ProtoError;

use super::{PARTIAL_DIR, Partial};
use crate::error::Error;

const ID: [u8; 16] = [1; 16];

fn names() -> Vec<String> {
    vec!["a".to_owned(), "b".to_owned()]
}

/// The longer bytes of a failed chunk must not stay behind a shorter resend, in either file.
#[test]
fn a_chunk_that_failed_halfway_leaves_nothing_behind() {
    let tmp = tempfile::TempDir::new().unwrap();
    let mut partial = Partial::new(tmp.path(), ID, names()).unwrap();
    partial.write(0, b"abc").unwrap();
    partial.commit().unwrap();
    partial.write(0, b"XXXXXXXX").unwrap();
    partial.write(1, b"YYYYYYYY").unwrap();
    partial.abort();
    partial.write(0, b"def").unwrap();
    partial.write(1, b"gh").unwrap();
    partial.commit().unwrap();
    let done = partial.finish().unwrap();
    assert_eq!(fs::read(&done[0]).unwrap(), b"abcdef");
    assert_eq!(fs::read(&done[1]).unwrap(), b"gh");
}

#[test]
fn when_one_partial_cannot_be_made_those_already_made_go() {
    let tmp = tempfile::TempDir::new().unwrap();
    let staging = tmp.path().join(PARTIAL_DIR);
    let part = |n| staging.join(format!("{}-{n}.partial", hex::encode(ID)));
    fs::create_dir_all(&staging).unwrap();
    fs::write(part(1), b"in the way").unwrap();
    assert!(matches!(
        Partial::new(tmp.path(), ID, names()),
        Err(Error::Io(_))
    ));
    assert!(!part(0).exists());
    assert_eq!(fs::read(part(1)).unwrap(), b"in the way");
}

#[test]
fn a_resume_that_does_not_fit_what_is_there_is_refused() {
    let tmp = tempfile::TempDir::new().unwrap();
    drop(Partial::new(tmp.path(), ID, names()).unwrap());
    let staging = tmp.path().join(PARTIAL_DIR);
    let first = staging.join(format!("{}-0.partial", hex::encode(ID)));
    fs::write(&first, b"abc").unwrap();
    let rejected = |lengths: &[u64]| {
        matches!(
            Partial::resume(tmp.path(), ID, names(), lengths),
            Err(Error::Proto(ProtoError::Rejected))
        )
    };
    // One length for two files.
    assert!(rejected(&[3]));
    // Shorter than what was committed: it is not filled up with zeros.
    assert!(rejected(&[4, 0]));
    assert_eq!(fs::read(&first).unwrap(), b"abc");
}
