use super::*;

fn home() -> (tempfile::TempDir, Home) {
    let tmp = tempfile::TempDir::new().unwrap();
    let home = Home::open(Some(tmp.path().join("home")));
    (tmp, home)
}

fn write_record(dir: &PathBuf, created: u64) {
    fs::create_dir_all(dir).unwrap();
    let record = serde_json::json!({"name": "a.bin", "size": 1, "device": "b",
        "created": created, "expires": created + 3600, "objects": [],
        "delivered": 0, "state": "sending", "manifest_hash": null});
    fs::write(dir.join(RECORD), record.to_string()).unwrap();
}

#[test]
fn prune_removes_transfers_older_than_seven_days() {
    let (_tmp, home) = home();
    let root = home.dir.join(OUTGOING_DIR);
    let old = root.join("old");
    let fresh = root.join("fresh");
    write_record(&old, 1_000);
    write_record(&fresh, 1_000 + 7 * 24 * 3600);
    let now = 1_000 + 7 * 24 * 3600 + 1;
    prune(&home, now);
    assert!(!old.exists());
    assert!(fresh.exists());
}

#[test]
fn prune_removes_an_expired_spool() {
    let (_tmp, home) = home();
    write_record(&home.dir.join(OUTGOING_DIR).join("e"), 1_000);
    prune(&home, 4_601);
    assert!(!home.dir.join(OUTGOING_DIR).join("e").exists());
}

/// A crash between making the folder and writing its record.
#[test]
fn prune_removes_a_folder_that_never_got_its_record() {
    let (_tmp, home) = home();
    let dir = home.dir.join(OUTGOING_DIR).join("no-record");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(SPOOL), b"x").unwrap();
    // It may be one that is being made now.
    let now = crate::state::now();
    prune(&home, now);
    prune(&home, now + 3_000);
    assert!(dir.exists());
    prune(&home, now + 3_700);
    assert!(!dir.exists());
}

/// One of 100 GB, or the computer slept meanwhile.
#[test]
fn prune_leaves_what_is_still_being_sealed() {
    let (_tmp, home) = home();
    let (tid, later) = ([7u8; 16], 1_000 + 3 * 3600);
    let dir = home.dir.join(OUTGOING_DIR).join(hex::encode(tid));
    let sealing = || Spool::create(&home, tid, "a", 3, "b", 1_000, 1_000_000).unwrap();
    let mut spool = sealing();
    spool.put(1, b"one").unwrap();
    prune(&home, later);
    spool.set_head(vec![1]).unwrap();
    prune(&home, later);
    assert!(Spool::open(&home, tid).is_ok());
    // Left half done by a process that ended.
    spool.remove().unwrap();
    drop(sealing());
    prune(&home, later);
    assert!(!dir.exists());
}

#[test]
fn the_transfer_has_private_permissions_and_resumes_its_delivery() {
    let (_tmp, home) = home();
    let tid = [7u8; 16];
    let mut spool = Spool::create(&home, tid, "photo.bin", 3, "b", 100, 200).unwrap();
    spool.put(1, b"one").unwrap();
    spool.set_head(vec![1, 2, 3]).unwrap();
    let dir = home.dir.join(OUTGOING_DIR).join(hex::encode(tid));
    let mode = |p: &std::path::Path, want| {
        if let Some(mode) = crate::fsx::mode(p) {
            assert_eq!(mode, want, "{}", p.display());
        }
    };
    mode(&dir, 0o700);
    for name in [SPOOL, HEAD, RECORD] {
        mode(&dir.join(name), 0o600);
    }
    assert!(spool.note(0).unwrap());
    assert!(!spool.note(0).unwrap());
    let mut opened = Spool::open(&home, tid).unwrap();
    assert_eq!(opened.delivered(), 1);
    assert_eq!(opened.head().unwrap(), vec![1, 2, 3]);
    assert_eq!(opened.object(0).unwrap().1, b"one");
    opened.remove().unwrap();
    assert!(!dir.exists());
}
