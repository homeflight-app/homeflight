//! The connection of a round that ended, while a send of it goes on.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::time::Duration;

use common::{fake_receiver, paired_cores};
use tokio::time::{sleep, timeout};

/// Left open, it and the next round's take the mailbox from each other, and each time the relay offers again
/// all that waits.
#[tokio::test(flavor = "multi_thread")]
async fn a_round_that_ends_leaves_the_relay_though_a_send_holds_its_client() {
    let (_a, _b, relay) = paired_cores().await;
    let home = relay.homes.path().join("a");
    let (_, before) = fake_receiver(&home).await;
    let held = before.outbox();
    before.close().await;
    let left = async {
        while held.connected() {
            sleep(Duration::from_millis(20)).await;
        }
    };
    let left = timeout(Duration::from_secs(2), left).await;
    left.expect("still connected");
    let (_, after) = fake_receiver(&home).await;
    let after = after.outbox();
    for _ in 0..150 {
        assert!(after.connected(), "its mailbox was taken");
        sleep(Duration::from_millis(20)).await;
    }
}
