use std::fs::OpenOptions;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

use super::clean_stale;
use crate::parked;
use crate::partial::PARTIAL_DIR;
use crate::partial::fixture::Fixture;

fn age_files(staging: &Path, names: &[String]) {
    let old = SystemTime::now() - Duration::from_hours(25);
    for name in names {
        OpenOptions::new()
            .write(true)
            .open(staging.join(name))
            .unwrap()
            .set_modified(old)
            .unwrap();
    }
}

#[tokio::test]
async fn stale_transfers_go_while_receive_runs() {
    let f = Fixture::new();
    let (tid, head, _) = f.sealed("old.bin", b"test data");
    parked::create(&f.dir, &tid, &head).unwrap();
    let staging = f.dir.join(PARTIAL_DIR);
    let hex = hex::encode(tid);
    age_files(&staging, &[format!("{hex}.head"), format!("{hex}.next")]);
    let mut last = Instant::now();
    clean_stale(&f.dir, &mut last, Duration::from_secs(1), Instant::now());
    assert!(
        parked::exists(&f.dir, &tid),
        "a transfer was cleaned before its hour"
    );
    // The first time only marks it.
    tokio::time::sleep(Duration::from_secs(1)).await;
    clean_stale(&f.dir, &mut last, Duration::from_secs(1), Instant::now());
    age_files(&staging, &[format!("{hex}.stale")]);
    tokio::time::sleep(Duration::from_secs(1)).await;
    clean_stale(&f.dir, &mut last, Duration::from_secs(1), Instant::now());
    assert!(
        !parked::exists(&f.dir, &tid),
        "a stale transfer stayed while receive ran"
    );
}
