//! A file of a parked transfer that the system does not let be opened for a while.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::time::{Instant, SystemTime};

use crate::partial::PARTIAL_DIR;
use crate::partial::fixture::{Fixture, object};
use crate::transfers::{Outcome, Transfers};

/// Held at the start and when the next chunk comes: once it is free the transfer goes on where it was.
#[test]
fn a_parked_transfer_whose_file_is_held_goes_on_later() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let (tid, head, chunks) = f.sealed("one.bin", &vec![7; 40 << 20]);
    let now = Instant::now();
    let mut t = Transfers::default();
    t.serve(&object(tid, 0, &head), &ctx, now).unwrap();
    let (n, bytes) = &chunks[0];
    t.serve(&object(tid, *n, bytes), &ctx, now).unwrap();
    drop(t);
    let hex = hex::encode(tid);
    for end in ["-0.partial", ".next", ".head"] {
        let path = f.dir.join(PARTIAL_DIR).join(format!("{hex}{end}"));
        let mode = |mode| fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        mode(0o000);
        let mut t = Transfers::default();
        t.start(&ctx, now, SystemTime::now());
        let (n, bytes) = &chunks[1];
        let _ = t.serve(&object(tid, *n, bytes), &ctx, now);
        mode(0o600);
        assert!(path.exists(), "{end}");
    }
    let mut t = Transfers::default();
    let mut last = None;
    for (n, bytes) in &chunks[1..] {
        last = Some(t.serve(&object(tid, *n, bytes), &ctx, now).unwrap());
    }
    assert!(matches!(last, Some(Outcome::Done(..))));
    assert_eq!(fs::read(f.dir.join("one.bin")).unwrap(), vec![7; 40 << 20]);
}
