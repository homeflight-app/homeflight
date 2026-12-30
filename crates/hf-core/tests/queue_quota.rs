//! A send that met the relay's daily limit: until the limit resets it tries the direct path only.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::fs;
use std::time::Duration;

use common::{
    CHILD, Relay, Restartable, delivered, paired_cores_on, pipe_only, run_child, send, until,
};
#[cfg(feature = "iroh")]
use common::{fake_receiver, options, state_of};
#[cfg(feature = "iroh")]
use hf_core::api::RelayConfig;
use hf_core::api::{Core, FileSource};
use hf_delivery::{SendState, WaitReason};

/// Whether this is the process that runs the test `name`: the queue's timer is set for a whole one.
#[cfg(feature = "iroh")]
fn in_child(name: &str) -> bool {
    let child = std::env::var_os(CHILD).is_some();
    if !child {
        run_child(name, &[(CHILD, "1"), ("HF_TEST_QUEUE_SECS", "1")]);
    }
    child
}

fn quota(state: &SendState) -> bool {
    matches!(state, SendState::Waiting(WaitReason::QuotaToday(_)))
}

/// Two homes with no direct path, on a relay whose daily limit a file of 200 KiB passes.
async fn pipe_only_pair() -> (Core, Core, Relay) {
    let server = Restartable::start_with_quota(Some(64 * 1024));
    let (a, b, relay) = paired_cores_on(server).await;
    pipe_only(&a, &relay.server.url).await;
    pipe_only(&b, &relay.server.url).await;
    (a, b, relay)
}

async fn send_big(relay: &Relay, a: &Core) -> String {
    let path = relay.homes.path().join("big");
    fs::write(&path, vec![7; 200 * 1024]).unwrap();
    let files = vec![FileSource::Path(path)];
    a.send_files("b", files).await.unwrap()
}

/// Gives `core` its direct path back.
#[cfg(feature = "iroh")]
async fn direct(core: &Core, url: &str) {
    let config = RelayConfig {
        url: url.to_owned(),
        dev: true,
        pin_cert: None,
        iroh_relay: None,
        iroh_pin_cert: None,
    };
    core.set_relay(config).await.unwrap();
}

#[cfg(feature = "iroh")]
#[tokio::test(flavor = "multi_thread")]
async fn a_spent_quota_is_passed_by_the_direct_path() {
    if !in_child("a_spent_quota_is_passed_by_the_direct_path") {
        return;
    }
    let (a, b, relay) = pipe_only_pair().await;
    drop(b);
    let home = relay.homes.path().join("b");
    // Until the limit is met `b` is played by hand: with no endpoint there is no direct path to it.
    let (state, mut fake) = fake_receiver(&home).await;
    a.start().await;
    // Both connected, or the send would find `b` off.
    while relay.server.live_connections() < 2 {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let id = send_big(&relay, &a).await;
    let mut bytes = Vec::new();
    while !quota(&state_of(&a, &id)) {
        let next = fake.next(&mut bytes);
        let _ = tokio::time::timeout(Duration::from_millis(100), next).await;
    }
    fake.close().await;
    drop(state);
    let b = Core::open(options(&home).0).unwrap();
    direct(&b, &relay.server.url).await;
    b.start().await;
    direct(&a, &relay.server.url).await;
    until(&a, &id, delivered).await;
    let got = fs::read(relay.homes.path().join("b/inbox/big")).unwrap();
    assert!(got == vec![7; 200 * 1024]);
    a.stop().await;
    b.stop().await;
}

#[cfg(feature = "iroh")]
#[tokio::test(flavor = "multi_thread")]
async fn a_spent_quota_with_nobody_there_sends_nothing_through_the_relay() {
    if !in_child("a_spent_quota_with_nobody_there_sends_nothing_through_the_relay") {
        return;
    }
    let (a, b, mut relay) = pipe_only_pair().await;
    drop(b);
    let (state, mut fake) = fake_receiver(&relay.homes.path().join("b")).await;
    a.start().await;
    while relay.server.live_connections() < 2 {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let id = send_big(&relay, &a).await;
    let mut bytes = Vec::new();
    while !quota(&state_of(&a, &id)) {
        let next = fake.next(&mut bytes);
        let _ = tokio::time::timeout(Duration::from_millis(100), next).await;
    }
    // What was on its way is taken first.
    while tokio::time::timeout(Duration::from_secs(2), fake.next(&mut bytes))
        .await
        .is_ok()
    {}
    relay.a_events.waiting();
    // Several looks, each with a direct try of 10 s at most. A card or folders are not the send's.
    let own = async {
        loop {
            let (tid, n) = fake
                .next(&mut bytes)
                .await
                .expect("the mailbox of `b` failed");
            if hex::encode(tid) == id {
                return n;
            }
        }
    };
    let came = tokio::time::timeout(Duration::from_secs(30), own).await;
    assert!(
        came.is_err(),
        "object {came:?} of the send went through the relay"
    );
    assert!(quota(&state_of(&a, &id)));
    for event in relay.a_events.waiting() {
        if let hf_core::api::Event::Transfer(told) = event {
            assert!(quota(&told.state), "{:?}", told.state);
        }
    }
    drop(state);
    a.stop().await;
}

/// A small send is no sign that there is no direct path: it often ends through the relay before one is found.
#[tokio::test(flavor = "multi_thread")]
async fn the_limit_is_said_only_once_a_send_that_tried_both_ways_meets_it() {
    let name = "the_limit_is_said_only_once_a_send_that_tried_both_ways_meets_it";
    if std::env::var_os(CHILD).is_none() {
        // Or they would find each other on the local network.
        let envs = [
            (CHILD, "1"),
            ("HF_TEST_QUEUE_SECS", "1"),
            ("HF_TEST_NO_LAN", "1"),
        ];
        return run_child(name, &envs);
    }
    let (a, b, mut relay) = pipe_only_pair().await;
    a.start().await;
    b.start().await;
    while relay.server.live_connections() < 2 {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let big = 200 * 1024;
    // Connected is not yet known as there: until then the forecast says that `b` is off.
    let known = async {
        while a.forecast("b", 1).await.unwrap().phrases[0].key != "plan.now" {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let known = tokio::time::timeout(Duration::from_secs(30), known).await;
    assert!(known.is_ok(), "`b` is never known as there");
    let unseen = a.forecast("b", big).await.unwrap();
    assert!(!unseen.blocked);
    assert_eq!(unseen.phrases, [], "neither the limit nor that it arrives");
    let (id, _) = send(&relay, &a, "small").await;
    until(&a, &id, delivered).await;
    let relayed = a.forecast("b", big).await.unwrap();
    assert_eq!(relayed, unseen);
    assert_eq!(a.forecast("b", 1).await.unwrap().phrases[0].key, "plan.now");

    let id = send_big(&relay, &a).await;
    if cfg!(not(feature = "iroh")) {
        // As in an iPhone's extension: the app, which has the direct path, goes on with it.
        let tried = |s: &SendState| matches!(s, SendState::Waiting(WaitReason::DeviceOn));
        until(&a, &id, tried).await;
        relay.a_events.waiting();
        // Several tries.
        tokio::time::sleep(Duration::from_secs(5)).await;
        for event in relay.a_events.waiting() {
            if let hf_core::api::Event::Transfer(told) = event {
                assert!(!quota(&told.state), "{:?}", told.state);
            }
        }
        assert_eq!(a.forecast("b", big).await.unwrap(), unseen);
        a.stop().await;
        return b.stop().await;
    }
    until(&a, &id, quota).await;
    let met = a.forecast("b", big).await.unwrap();
    assert!(met.blocked);
    assert_eq!(met.phrases[0].key, "plan.quota_today");
    a.cancel(&id).await.unwrap();
    assert_eq!(a.forecast("b", big).await.unwrap(), unseen);
    a.stop().await;
    b.stop().await;
}
