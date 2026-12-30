//! A receiver that dies in the middle of a big file on the direct path and starts again: the file arrives,
//! once, and the server does not carry the rest.
#![cfg(feature = "iroh")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use common::{Restartable, delivered, needs_multicast, options, paired_cores_on, state_of, until};
use hf_core::api::{Core, FileSource};
use hf_delivery::SendState;
use tokio::runtime::Runtime;
use tokio::time::sleep;

const MB: u64 = 1024 * 1024;
/// Ten chunks.
const SIZE: usize = 160 * 1024 * 1024;

/// The home that was killed, once it lets go of it, started again.
async fn again(home: &Path) -> Core {
    loop {
        if let Ok(core) = Core::open(options(home).0) {
            core.start().await;
            return core;
        }
        sleep(Duration::from_millis(100)).await;
    }
}

/// The MB that went by the server when the receiver is `away` for so long, with `quota` MB a day there.
async fn by_the_server(away: Duration, quota: u64) -> u64 {
    let server = Restartable::start_with_quota(Some(quota * MB));
    let (a, b, relay) = paired_cores_on(server).await;
    drop(b);
    let home = relay.homes.path().join("b");
    // In a runtime of its own, which ends without a word as a process that is killed.
    let theirs = Runtime::new().unwrap();
    let b = Core::open(options(&home).0).unwrap();
    let starting = async move { b.start().await };
    theirs.spawn(starting).await.unwrap();
    a.start().await;
    while relay.server.live_connections() < 2 {
        sleep(Duration::from_millis(20)).await;
    }
    sleep(Duration::from_secs(3)).await;
    let path = relay.homes.path().join("big");
    fs::write(&path, vec![7u8; SIZE]).unwrap();
    let files = vec![FileSource::Path(path)];
    let id = a.send_files("b", files).await.unwrap();
    until(&a, &id, |s| matches!(s, SendState::Sending(30..=60))).await;
    assert!(a.diagnostics().direct_bytes > 0, "it did not go direct");
    let before = a.diagnostics().relay_bytes;
    let start = Instant::now();
    theirs.shutdown_background();
    sleep(away).await;
    let b = again(&home).await;
    let mut told = None;
    while !delivered(&state_of(&a, &id)) {
        let state = state_of(&a, &id);
        assert!(start.elapsed() < Duration::from_mins(5), "stays {state:?}");
        let now = a.diagnostics();
        let now = (now.direct_bytes / MB, now.relay_bytes / MB);
        if told.replace(now) != Some(now) {
            let secs = start.elapsed().as_secs();
            eprintln!("{secs} s: {now:?} MB, {state:?}");
        }
        sleep(Duration::from_millis(250)).await;
    }
    eprintln!("arrived after {:?}", start.elapsed());
    let inbox = fs::read_dir(home.join("inbox")).unwrap();
    let files = inbox.map(|entry| entry.unwrap().path());
    let files: Vec<_> = files.filter(|path| path.is_file()).collect();
    assert_eq!(files.len(), 1, "{files:?}");
    assert!(fs::read(&files[0]).unwrap() == vec![7u8; SIZE]);
    let server = a.diagnostics().relay_bytes - before;
    a.stop().await;
    b.stop().await;
    server / MB
}

#[tokio::test(flavor = "multi_thread")]
async fn a_receiver_that_starts_again_gets_the_rest_by_the_direct_path() {
    if !needs_multicast("a_receiver_that_starts_again_gets_the_rest_by_the_direct_path").await {
        return;
    }
    let server = by_the_server(Duration::from_secs(3), 1 << 20).await;
    assert!(server <= 16, "{server} MB went by the server");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "4 minutes; run it when the ways of a send change"]
async fn one_away_for_a_minute_gets_it_all_with_the_quota_spent_or_not() {
    for quota in [1 << 20, 1] {
        let server = by_the_server(Duration::from_mins(1), quota).await;
        assert!(server <= 16, "{server} MB went by the server");
    }
}
