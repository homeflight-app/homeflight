//! One command per home: `receive` holds the home and another command is refused until it stops.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::time::Duration;

use common::receiver::start_receiver;
use common::{dirs, home, run, start_relay};

#[tokio::test(flavor = "multi_thread")]
async fn second_command_on_a_home_is_refused() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let dir = tmp.path().join("received");

    let receiver = start_receiver(&a, &dir, false).await;
    let (ok, _out, err) = run(&a, &["relay", "set", &relay, "--dev"]).await;
    assert!(!ok, "relay set must be refused while receive runs: {err}");
    assert!(err.contains("another hf-cli command"), "{err}");

    let (ok, _out, err) = run(&a, &["devices"]).await;
    assert!(ok, "devices does not hold the home lock: {err}");

    receiver.kill().await;
    let mut stopped = false;
    for _ in 0..100 {
        let (ok, _out, err) = run(&a, &["relay", "set", &relay, "--dev"]).await;
        if ok {
            stopped = true;
            break;
        }
        assert!(err.contains("another hf-cli command"), "{err}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(stopped, "relay set must succeed after receive stops");
}
