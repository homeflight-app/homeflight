//! Card queries between relay clients (§8.9).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::time::Duration;

use common::*;
use hf_proto::relay::QueryKind;
use hf_transport_relay::{Event, RelayClient, token_hash};
use tokio::sync::mpsc;

const TOKEN: [u8; 16] = [9; 16];
const OTHER: [u8; 16] = [10; 16];
const DEVICE: [u8; 16] = [0xd1; 16];

/// A (seed 1), live with `TOKEN` registered, and B (seed 2), a second live client.
async fn pair(r: &Rig) -> (RelayClient, mpsc::Receiver<Event>, RelayClient) {
    let (a, events) = client(r, 1).await;
    a.register_tokens(&[token_hash(&TOKEN)], &[]);
    let (b, b_events) = client(r, 2).await;
    std::mem::forget(b_events); // keep the event channel open
    for _ in 0..100 {
        if b.presence(&mailbox_id(1), &TOKEN).await.unwrap().is_some() {
            return (a, events, b);
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("token never became live");
}

#[tokio::test]
async fn card_query_round_trip() {
    let r = rig(|_| {}).await;
    let (a, mut a_events, b) = pair(&r).await;
    let asked = async { b.card_query(&mailbox_id(1), &TOKEN, &DEVICE).await };
    let answered = async {
        let Event::Query(q) = wait_for(&mut a_events, |e| matches!(e, Event::Query(_))).await
        else {
            panic!()
        };
        assert_eq!(q.kind, QueryKind::Card);
        assert_eq!(q.device, DEVICE);
        a.query_reply(q.id, Some(b"hello".to_vec()));
    };
    let (got, ()) = tokio::join!(asked, answered);
    assert_eq!(got.unwrap(), Some(b"hello".to_vec()));
    a.close().await;
    b.close().await;
}

#[tokio::test]
async fn card_query_refused_is_none() {
    let r = rig(|_| {}).await;
    let (a, mut a_events, b) = pair(&r).await;
    let asked = async { b.card_query(&mailbox_id(1), &TOKEN, &DEVICE).await };
    let answered = async {
        let Event::Query(q) = wait_for(&mut a_events, |e| matches!(e, Event::Query(_))).await
        else {
            panic!()
        };
        a.query_reply(q.id, None);
    };
    let (got, ()) = tokio::join!(asked, answered);
    assert_eq!(got.unwrap(), None);
    a.close().await;
    b.close().await;
}

#[tokio::test]
async fn card_query_with_an_unknown_token_is_none() {
    let r = rig(|_| {}).await;
    let (a, mut a_events, b) = pair(&r).await;
    wait_for(&mut a_events, |e| matches!(e, Event::Connected(_))).await;
    let got = b.card_query(&mailbox_id(1), &OTHER, &DEVICE).await;
    assert_eq!(got.unwrap(), None);
    let quiet = tokio::time::timeout(Duration::from_millis(300), async {
        while let Some(e) = a_events.recv().await {
            if matches!(e, Event::Query(_)) {
                return;
            }
        }
    })
    .await;
    assert!(quiet.is_err(), "A was asked for an unknown token");
    a.close().await;
    b.close().await;
}

#[tokio::test]
async fn wake_token_query_round_trip() {
    let r = rig(|_| {}).await;
    let (a, mut a_events, b) = pair(&r).await;
    let asked = async { b.wake_token_query(&mailbox_id(1), &TOKEN, &DEVICE).await };
    let answered = async {
        let Event::Query(q) = wait_for(&mut a_events, |e| matches!(e, Event::Query(_))).await
        else {
            panic!()
        };
        assert_eq!(q.kind, QueryKind::WakeToken);
        assert_eq!(q.device, DEVICE);
        a.query_reply(q.id, Some(b"hello".to_vec()));
    };
    let (got, ()) = tokio::join!(asked, answered);
    assert_eq!(got.unwrap(), Some(b"hello".to_vec()));
    a.close().await;
    b.close().await;
}
