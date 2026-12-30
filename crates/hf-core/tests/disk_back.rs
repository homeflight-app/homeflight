//! The disk of the inbox goes while a file comes by the direct path, and comes back.
#![cfg(all(target_os = "linux", feature = "iroh"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::time::{Duration, Instant};

use common::{delivered, needs_multicast, options, paired_cores, state_of, until};
use hf_core::api::{Core, FileSource};
use hf_core::fsx::mount_of;
use tempfile::TempDir;

const CHUNK: usize = 16 * 1024 * 1024;

/// Opens `home` again once the old core's tasks freed its lock.
async fn reopen(home: &Path) -> Core {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match Core::open(options(home).0) {
            Ok(core) => return core,
            Err(error) if Instant::now() >= deadline => panic!("{error}"),
            Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
        }
    }
}

/// Whether a chunk is written in the staging folder of `inbox`.
fn begun(inbox: &Path) -> bool {
    let staged = fs::read_dir(inbox.join(".homeflight-partial"));
    let mut staged = staged.into_iter().flatten().flatten();
    staged.any(|file| file.path().extension() == Some("next".as_ref()))
}

/// The sender said all it had to say and waits a minute for the answer: the receiver has to ask.
#[tokio::test(flavor = "multi_thread")]
async fn what_the_direct_path_brought_with_the_disk_away_is_asked_for_when_it_is_back() {
    let name = "what_the_direct_path_brought_with_the_disk_away_is_asked_for_when_it_is_back";
    if !needs_multicast(name).await {
        return;
    }
    let (a, b, mut relay) = paired_cores().await;
    relay.server.stop();
    drop((a, b));
    let homes = relay.homes.path();
    let inbox = homes.join("b/inbox");
    // A link to another disk is a mount point with and without its disk.
    let disk = TempDir::new_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let _ = fs::remove_dir_all(&inbox);
    symlink(disk.path(), &inbox).unwrap();
    if mount_of(&inbox).as_deref() != Some(&inbox) {
        eprintln!("SKIPPED {name}: the target folder and the temporary one are on one disk");
        return;
    }
    let (a, b) = (
        reopen(&homes.join("a")).await,
        reopen(&homes.join("b")).await,
    );
    b.start().await;
    a.start().await;
    // The last chunk is a small one, and comes with the disk away.
    let data = vec![7; 2 * CHUNK + 1000];
    let path = homes.join("big");
    fs::write(&path, &data).unwrap();
    let id = a.send_files("b", vec![FileSource::Path(path)]).await;
    let id = id.unwrap();
    let first = async {
        while !begun(&inbox) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let first = tokio::time::timeout(Duration::from_mins(1), first).await;
    first.expect("nothing comes by the direct path");

    fs::remove_file(&inbox).unwrap();
    fs::create_dir(&inbox).unwrap();
    // Time for all the rest to come, and be refused: a debug build writes a chunk in some seconds.
    tokio::time::sleep(Duration::from_secs(12)).await;
    assert!(!delivered(&state_of(&a, &id)));
    assert_eq!(fs::read_dir(&inbox).unwrap().count(), 0);

    fs::remove_dir(&inbox).unwrap();
    symlink(disk.path(), &inbox).unwrap();
    let whole = tokio::time::timeout(Duration::from_secs(40), until(&a, &id, delivered)).await;
    whole.expect("nobody asked for the rest");
    assert!(fs::read(inbox.join("big")).unwrap() == data);
    a.stop().await;
    b.stop().await;
}
