//! The states the queue drives, and what wakes it: a stall, a rejected block, the daily quota, an
//! envelope from the peer and a reconnection.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::fs;
use std::time::Duration;

use common::fake::{say, send_big, take};
use common::{
    CHILD, Relay, Restartable, WAITING, delivered, fake_receiver, paired_cores, paired_cores_on,
    pipe_only, run_child, send, state_of, until,
};
use hf_core::api::{Core, FileSource};
use hf_core::control::Reply;
use hf_core::pipe::Receiver;
use hf_core::state::{self, State};
use hf_delivery::{SendState, WaitReason};

#[tokio::test(flavor = "multi_thread")]
async fn a_stalled_send_goes_back_to_the_queue() {
    if std::env::var_os(CHILD).is_none() {
        let name = "a_stalled_send_goes_back_to_the_queue";
        // Longer than the 10 s the direct path takes to give up.
        return run_child(name, &[(CHILD, "1"), ("HF_TEST_STALL_SECS", "15")]);
    }
    let (a, b, relay) = paired_cores().await;
    let (_, mut fake) = fake_receiver(&relay.homes.path().join("b")).await;
    a.start().await;
    // Two whole chunks: a smaller last one is swallowed by the sockets and has the longer limit.
    let id = send_big(&relay, &a, 32 * 1024 * 1024).await;
    // The head and a chunk, and then it takes nothing more.
    take(&mut fake, 2).await;
    until(&a, &id, |s| matches!(s, SendState::Sending(_))).await;
    until(&a, &id, |s| *s == WAITING).await;
    fake.close().await;
    b.start().await;
    a.stop().await;
    a.start().await;
    until(&a, &id, delivered).await;
    a.stop().await;
    b.stop().await;
}

/// Answers `transfer` as `b` would when its first chunk arrives damaged.
async fn ask_again(state: &State, receiver: &Receiver, transfer: [u8; 16]) {
    let reply = Reply::Retry {
        transfer,
        chunks: vec![1],
        // The second time it breaks.
        attempt: 2,
    };
    say(state, receiver, &reply).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rejected_block_is_retrying() {
    let (a, _b, mut relay) = paired_cores().await;
    let (state, mut fake) = fake_receiver(&relay.homes.path().join("b")).await;
    a.start().await;
    let id = send_big(&relay, &a, 20 * 1024 * 1024).await;
    // Its first chunk: the card of `a` comes too, and an answer before the chunk has nothing to send again.
    let first = async {
        let mut bytes = Vec::new();
        loop {
            match fake.next(&mut bytes).await.unwrap() {
                (transfer, 1) if hex::encode(transfer) == id => return transfer,
                _ => {}
            }
        }
    };
    let first = tokio::time::timeout(Duration::from_mins(1), first).await;
    let transfer = first.expect("the first chunk within 60 s");
    ask_again(&state, &fake, transfer).await;
    let taking = tokio::spawn(async move {
        take(&mut fake, 20).await;
    });
    loop {
        let told = relay.a_events.any_transfer().await;
        assert_eq!(told.id, id);
        if told.state == SendState::Retrying {
            assert_eq!(told.phrase.key, "state.retrying");
            break;
        }
    }
    taking.abort();
    a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_spent_quota_waits_until_it_resets() {
    if std::env::var_os(CHILD).is_none() {
        let name = "a_spent_quota_waits_until_it_resets";
        return run_child(name, &[(CHILD, "1"), ("HF_TEST_NO_LAN", "1")]);
    }
    let server = Restartable::start_with_quota(Some(64 * 1024));
    let (a, b, relay) = paired_cores_on(server).await;
    pipe_only(&a, &relay.server.url).await;
    pipe_only(&b, &relay.server.url).await;
    a.start().await;
    b.start().await;
    // Both connected, or the send would find `b` off.
    while relay.server.live_connections() < 2 {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let id = send_big(&relay, &a, 200 * 1024).await;
    let quota = |s: &SendState| matches!(s, SendState::Waiting(WaitReason::QuotaToday(_)));
    until(&a, &id, quota).await;
    let SendState::Waiting(WaitReason::QuotaToday(resets)) = state_of(&a, &id) else {
        panic!("{:?}", state_of(&a, &id));
    };
    assert!(resets > state::now());
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_spent_quota_with_big_pieces_waits_until_it_resets() {
    if std::env::var_os(CHILD).is_none() {
        let name = "a_spent_quota_with_big_pieces_waits_until_it_resets";
        return run_child(name, &[(CHILD, "1"), ("HF_TEST_NO_LAN", "1")]);
    }
    let server = Restartable::start_with_quota(Some(64 * 1024));
    let (a, b, relay) = paired_cores_on(server).await;
    pipe_only(&a, &relay.server.url).await;
    pipe_only(&b, &relay.server.url).await;
    a.start().await;
    b.start().await;
    // Both connected, or the send would find `b` off.
    while relay.server.live_connections() < 2 {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let id = send_big(&relay, &a, 3 * 1024 * 1024).await;
    let quota = |s: &SendState| matches!(s, SendState::Waiting(WaitReason::QuotaToday(_)));
    until(&a, &id, quota).await;
    a.stop().await;
    b.stop().await;
}

/// A send from `a` that found `b` off, past its direct try: only the 30 s timer is left.
async fn waiting_send(relay: &Relay, a: &Core) -> String {
    a.start().await;
    let (id, _) = send(relay, a, "late").await;
    until(a, &id, |s| *s == WAITING).await;
    tokio::time::sleep(Duration::from_secs(12)).await;
    id
}

/// Delivered well before the timer.
async fn soon_delivered(a: &Core, id: &str) {
    let sent = until(a, id, delivered);
    let soon = tokio::time::timeout(Duration::from_secs(12), sent).await;
    assert!(soon.is_ok(), "stays {:?}", state_of(a, id));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_envelope_from_the_peer_wakes_its_sends() {
    let (a, b, relay) = paired_cores().await;
    // `b` greets `a` now, and so not again at its next start.
    a.start().await;
    b.start().await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    b.stop().await;
    let id = waiting_send(&relay, &a).await;
    b.start().await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(state_of(&a, &id), WAITING, "nothing told `a` yet");
    let hello = relay.homes.path().join("hello");
    fs::write(&hello, "hi").unwrap();
    b.send_files("a", vec![FileSource::Path(hello)])
        .await
        .unwrap();
    soon_delivered(&a, &id).await;
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reconnection_sends_what_waits() {
    let (a, b, mut relay) = paired_cores().await;
    let id = waiting_send(&relay, &a).await;
    b.start().await;
    relay.server.restart();
    soon_delivered(&a, &id).await;
    a.stop().await;
    b.stop().await;
}
