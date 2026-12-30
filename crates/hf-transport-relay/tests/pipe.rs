//! The pipe, registration, reconnect and quota against an in-process relay.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::time::Duration;

use common::*;
use hf_proto::Error;
use hf_proto::relay::QuotaTier;
use hf_transport_relay::{ClientError, Event, RelayConfig, RelaySender, token_hash};

const TOKEN: [u8; 16] = [9; 16];

#[tokio::test]
async fn registers_with_pow_and_the_live_connection_welcomes() {
    let r = rig(|_| {}).await;
    let (c, mut events) = client(&r, 1).await;
    let Event::Connected(q) = wait_for(&mut events, |e| matches!(e, Event::Connected(_))).await
    else {
        panic!()
    };
    assert_eq!(q.tier, QuotaTier::Free);
    assert_eq!(c.quota_status().unwrap().tier, QuotaTier::Free);
    c.close().await;
}

async fn pair(
    r: &Rig,
) -> (
    hf_transport_relay::RelayClient,
    hf_transport_relay::RelayClient,
) {
    let (receiver, rx) = client(r, 1).await;
    std::mem::forget(rx); // keep the event channel open
    receiver.register_tokens(&[token_hash(&TOKEN)], &[]);
    let (sender, tx) = client(r, 2).await;
    std::mem::forget(tx);
    for _ in 0..50 {
        if sender
            .presence(&mailbox_id(1), &TOKEN)
            .await
            .unwrap()
            .is_some()
        {
            return (sender, receiver);
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("token never became live");
}

async fn move_object(r: &Rig, put_first: bool, size: usize) -> Vec<u8> {
    let (sender, receiver) = pair(r).await;
    let data = pattern(size, 0);
    let put = async {
        sender
            .send_object(
                &mailbox_id(1),
                &T,
                1,
                &TOKEN,
                size as u64,
                std::io::Cursor::new(data.clone()),
            )
            .await
            .unwrap()
    };
    let get = async {
        let mut out = Vec::new();
        let got = receiver.recv_object(&T, 1, None, &mut out).await.unwrap();
        assert_eq!(got.length, size as u64);
        out
    };
    let delay = async |d| tokio::time::sleep(Duration::from_millis(d)).await;
    let (_, out) = if put_first {
        tokio::join!(put, async {
            delay(200).await;
            get.await
        })
    } else {
        tokio::join!(
            async {
                delay(200).await;
                put.await
            },
            get
        )
    };
    assert_eq!(out, data);
    out
}

#[tokio::test]
async fn an_object_moves_put_first() {
    let r = rig(|_| {}).await;
    move_object(&r, true, 300_000).await;
}

#[tokio::test]
async fn an_object_moves_get_first() {
    let r = rig(|_| {}).await;
    move_object(&r, false, 300_000).await;
}

/// A receiver on `r` and a sender with no mailbox and no connection of its own.
async fn mailboxless(r: &Rig) -> (hf_transport_relay::RelayClient, RelaySender) {
    let (old, receiver) = pair(r).await;
    old.close().await;
    (receiver, RelaySender::new(config(r.proxy.addr)).unwrap())
}

#[tokio::test]
async fn a_sender_without_a_mailbox_puts_into_a_pipe() {
    let r = rig(|_| {}).await;
    let (receiver, sender) = mailboxless(&r).await;
    let data = pattern(300_000, 0);
    let (mailbox, body) = (mailbox_id(1), std::io::Cursor::new(data.clone()));
    let mut out = Vec::new();
    let (put, got) = tokio::join!(
        sender.send_object(&mailbox, &T, 1, &TOKEN, 300_000, body),
        receiver.recv_object(&T, 1, None, &mut out)
    );
    put.unwrap();
    got.unwrap();
    assert_eq!(out, data);
    let live = sender.presence(&mailbox, &TOKEN).await.unwrap();
    assert!(live.is_some(), "it also sees the mailbox that is on");
}

#[tokio::test]
async fn its_presence_is_none_for_a_mailbox_that_is_off() {
    let r = rig(|_| {}).await;
    let sender = RelaySender::new(config(r.proxy.addr)).unwrap();
    let live = sender.presence(&mailbox_id(1), &TOKEN).await.unwrap();
    assert!(live.is_none());
}

#[test]
fn a_sender_takes_http_only_in_dev() {
    let config = RelayConfig::new("http://relay.example", "http://relay.example");
    let refused = RelaySender::new(config).map(|_| ());
    assert_eq!(refused, Err(ClientError::Insecure));
}

#[tokio::test]
async fn the_live_connection_comes_back_and_the_tokens_with_it() {
    let r = rig(|_| {}).await;
    let mut cfg = config(r.proxy.addr);
    cfg.reconnect_min = Duration::from_millis(50);
    let (receiver, mut events) = hf_transport_relay::RelayClient::connect(cfg, keys(1))
        .await
        .unwrap();
    receiver.register_tokens(&[token_hash(&TOKEN)], &[]);
    let (sender, _tx) = client(&r, 2).await;
    let live = async || {
        for _ in 0..100 {
            if sender
                .presence(&mailbox_id(1), &TOKEN)
                .await
                .unwrap()
                .is_some()
            {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        false
    };
    assert!(live().await);
    r.proxy.cut();
    wait_for(&mut events, |e| matches!(e, Event::Disconnected)).await;
    wait_for(&mut events, |e| matches!(e, Event::Connected(_))).await;
    assert!(live().await, "tokens are registered again");
    receiver.close().await;
}

#[tokio::test]
async fn an_exhausted_quota_is_a_typed_error_with_the_status() {
    let r = rig(|c| c.limits.free_quota = 1000).await;
    let (sender, receiver) = pair(&r).await;
    let big = vec![1u8; 2000];
    let err = sender
        .send_object(
            &mailbox_id(1),
            &T,
            1,
            &TOKEN,
            2000,
            std::io::Cursor::new(big),
        )
        .await
        .unwrap_err();
    let ClientError::Relay {
        code,
        quota,
        retry_after,
    } = err
    else {
        panic!("{err:?}")
    };
    assert_eq!(code, Error::QuotaExceeded);
    let q = quota.expect("HF-Quota-Status");
    assert_eq!((q.tier, q.left), (QuotaTier::Free, 1000));
    assert!(retry_after.is_some());
    drop(receiver);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_exhausted_quota_mid_upload_is_the_same_typed_error() {
    let r = rig(|c| c.limits.free_quota = 1 << 20).await;
    let (sender, receiver) = pair(&r).await;
    let big = vec![1u8; 3 << 20];
    let err = sender
        .send_object(
            &mailbox_id(1),
            &T,
            1,
            &TOKEN,
            3 << 20,
            std::io::Cursor::new(big),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code(), Some(Error::QuotaExceeded), "{err:?}");
    let ClientError::Relay { quota, .. } = err else {
        panic!("{err:?}")
    };
    assert_eq!(quota.expect("HF-Quota-Status").left, 1 << 20);
    drop(receiver);
}
