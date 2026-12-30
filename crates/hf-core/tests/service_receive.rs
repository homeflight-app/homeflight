//! `Core::start`: a started core receives, and `stop` ends it.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{Relay, options, paired_cores};
use hf_core::api::{Core, Direction, Transfer};
use hf_core::report::Report;
use hf_core::send::{SendRequest, Via, send};
use hf_core::state::Home;

struct Quiet;

impl Report for Quiet {
    fn say(&self, _line: &str) {}

    fn result(&self, _value: &serde_json::Value, _text: &str) {}
}

/// `b` sends `name` to `a` by the relay; `retry_for` 0 is one try.
async fn send_to_a(relay: &Relay, name: &str, retry_for: u64) -> Result<(), hf_core::Error> {
    let path = relay.homes.path().join(name);
    std::fs::write(&path, b"hello").unwrap();
    let home = Home::open(Some(relay.homes.path().join("b")));
    let request = SendRequest {
        paths: vec![path],
        to: Some("a".into()),
        via: Via::Relay,
        folder: None,
        resume: None,
        retry_for,
    };
    Box::pin(send(&home, &Quiet, request)).await
}

/// The file `a` was told of is in its inbox.
fn assert_received(relay: &Relay, transfer: &Transfer, name: &str) {
    let inbox = relay.homes.path().join("a/inbox");
    assert_eq!(transfer.direction, Direction::Received);
    assert_eq!(transfer.peer_name, "b");
    assert_eq!(transfer.names, [name]);
    assert_eq!(transfer.bytes, 5);
    assert_eq!(transfer.path.as_deref(), Some(inbox.as_path()));
    assert_eq!(transfer.phrase.key, "transfer.received");
    assert_eq!(std::fs::read(inbox.join(name)).unwrap(), b"hello");
}

/// Drops the last handle of `a` and opens its home again: fails while a task still holds it.
fn reopen_a(a: Core, relay: &Relay) {
    drop(a);
    let (options, _events) = options(&relay.homes.path().join("a"));
    Core::open(options).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_started_core_receives_a_file() {
    let (a, _b, mut relay) = paired_cores().await;
    a.start().await;
    send_to_a(&relay, "one.txt", 20).await.unwrap();
    let transfer = relay.a_events.transfer().await;
    assert_received(&relay, &transfer, "one.txt");
    a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_ends_the_tasks() {
    let (a, _b, mut relay) = paired_cores().await;
    a.start().await;
    send_to_a(&relay, "one.txt", 20).await.unwrap();
    relay.a_events.transfer().await;
    a.stop().await;
    assert!(send_to_a(&relay, "two.txt", 0).await.is_err());
    reopen_a(a, &relay);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_service_reconnects_after_the_relay_restarts() {
    let (a, _b, mut relay) = paired_cores().await;
    a.start().await;
    send_to_a(&relay, "one.txt", 20).await.unwrap();
    relay.a_events.transfer().await;
    relay.server.restart();
    send_to_a(&relay, "two.txt", 40).await.unwrap();
    let transfer = relay.a_events.transfer().await;
    assert_received(&relay, &transfer, "two.txt");
    a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn start_twice_is_one_service() {
    let (a, _b, mut relay) = paired_cores().await;
    a.start().await;
    a.start().await;
    send_to_a(&relay, "one.txt", 20).await.unwrap();
    relay.a_events.transfer().await;
    assert!(relay.a_events.no_transfer());
    a.stop().await;
    reopen_a(a, &relay);
}
