//! Wake (§8.8): every answer and reject path, and what reaches `hf-push`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "pipe_client/mod.rs"]
mod client;
mod common;
#[path = "fake_push/mod.rs"]
mod push;

use std::sync::atomic::Ordering;
use std::time::Duration;

use tokio::time::timeout;

use client::{Rig, Source, connected, mailbox_hex, offline, rig, send, token_header};
use hf_crypto::ids;
use hf_crypto::keys::{MailboxKey, Signer};
use hf_proto::Error;
use hf_proto::push::PushOutcome;
use hf_proto::relay::{
    LiveToClient, LiveToRelay, RelayError, TokenUpdate, WakeRequest, format_hash_header,
};
use hf_relay::config::Config;
use push::{FakePush, fake_push, wake_token};

async fn with_push(outcome: PushOutcome) -> (Rig, FakePush) {
    let fake = fake_push(outcome).await;
    let url = fake.url.clone();
    (rig(|c| c.push_url = Some(url)).await, fake)
}

async fn error_of(res: client::Resp) -> (u16, Error) {
    let status = res.status;
    (status, RelayError::decode(&res.body().await).unwrap().code)
}

async fn post_wake(r: &Rig, who: &MailboxKey, t: u8, body: Vec<u8>) -> client::Resp {
    let target = format!("/v1/wake/{}", mailbox_hex(who));
    send(
        r.server.addr,
        "POST",
        &target,
        &[token_header(t)],
        Source::Bytes(body),
    )
    .await
}

fn wake_body(tag: u8) -> Vec<u8> {
    WakeRequest {
        token: wake_token(tag),
        notice: Some(vec![7; 30]),
        ..WakeRequest::default()
    }
    .encode()
}

#[tokio::test]
async fn a_wake_is_forwarded_with_the_path_mailbox_and_lets_the_sender_put_for_50_seconds() {
    let (r, fake) = with_push(PushOutcome::Sent).await;
    let who = offline(&r, 1).await;
    let put = |len: u64| {
        let target = client::target(&who, &client::T, 0);
        let (addr, h) = (r.server.addr, [token_header(4)]);
        async move { send(addr, "PUT", &target, &h, Source::Pattern(len)).await }
    };
    assert_eq!(
        put(5).await.status,
        404,
        "an offline mailbox without a wake: 404"
    );
    assert_eq!(post_wake(&r, &who, 4, wake_body(5)).await.status, 202);
    let seen = fake.seen.lock().unwrap().clone();
    assert_eq!(seen[0].mailbox, Some(ids::mailbox_id(&who.public())));
    assert_eq!(
        (seen[0].token.clone(), seen[0].notice.clone()),
        (wake_token(5), Some(vec![7; 30]))
    );
    assert_eq!(
        put(5).await.status,
        409,
        "admitted, and nobody came to receive: not-connected"
    );
    r.server.time.fetch_add(51, Ordering::Relaxed);
    assert_eq!(
        put(5).await.status,
        404,
        "50 seconds later the wake no longer counts"
    );
}

#[tokio::test]
async fn a_put_let_in_by_a_wake_is_offered_to_the_device_when_it_connects() {
    let fake = fake_push(PushOutcome::Sent).await;
    let url = fake.url.clone();
    let r = rig(|c| {
        c.push_url = Some(url);
        c.limits.pipe_wait_secs = 10;
    })
    .await;
    let who = offline(&r, 1).await;
    let mut puts = Vec::new();
    for (token, n) in [(4, 0), (6, 1)] {
        assert_eq!(post_wake(&r, &who, token, wake_body(5)).await.status, 202);
        let (addr, target) = (r.server.addr, client::target(&who, &client::T, n));
        let headers = [token_header(token)];
        puts.push(tokio::spawn(async move {
            send(addr, "PUT", &target, &headers, Source::Pattern(5)).await
        }));
        // In this order.
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let mut dev = connected(&r, 1, &[4]).await;
    let Some(LiveToClient::PipeOffer(offer)) = dev.recv().await else {
        panic!("no pipe-offer for the PUT that waited");
    };
    assert_eq!((offer.n, offer.length), (0, 5));
    let got = get(&r, &who, 0).await;
    assert_eq!(got.status, 200);
    assert_eq!(got.body().await, client::pattern(5, 0));
    // The other's token is not registered: nothing until it is.
    let early = timeout(Duration::from_millis(300), dev.recv()).await;
    assert!(early.is_err(), "{early:?}");
    let add = vec![ids::token_hash(&client::token(6))];
    let update = TokenUpdate {
        add,
        ..TokenUpdate::default()
    };
    dev.send(&LiveToRelay::Tokens(update)).await;
    let Some(LiveToClient::PipeOffer(offer)) = dev.recv().await else {
        panic!("no pipe-offer once the token is registered");
    };
    assert_eq!(offer.n, 1);
    assert_eq!(get(&r, &who, 1).await.body().await, client::pattern(5, 0));
    for put in puts {
        assert_eq!(put.await.unwrap().status, 200);
    }
}

async fn get(r: &Rig, who: &MailboxKey, n: u64) -> client::Resp {
    let target = client::target(who, &client::T, n);
    let headers = client::owner(r, who, "GET", &target, &[]);
    send(
        r.server.addr,
        "GET",
        &target,
        &headers,
        Source::Bytes(vec![]),
    )
    .await
}

#[tokio::test]
async fn a_wake_does_not_check_the_token_against_the_mailbox() {
    let (r, fake) = with_push(PushOutcome::Sent).await;
    let _dev = connected(&r, 1, &[1]).await;
    let who = MailboxKey::from_seed(&[1; 32]);
    assert_eq!(post_wake(&r, &who, 77, wake_body(5)).await.status, 202);
    let unknown = MailboxKey::from_seed(&[99; 32]);
    assert_eq!(post_wake(&r, &unknown, 77, wake_body(5)).await.status, 202);
    assert_eq!(fake.count(), 2);
}

#[tokio::test]
async fn every_wake_outcome_and_reject_has_its_code() {
    let (r, fake) = with_push(PushOutcome::Expired).await;
    let who = offline(&r, 1).await;
    for (outcome, status, code) in [
        (PushOutcome::Expired, 410, Error::Expired),
        (PushOutcome::RateLimited, 429, Error::RateLimited),
        (PushOutcome::Undecryptable, 502, Error::PushFailed),
        (PushOutcome::WrongUse, 502, Error::PushFailed),
        (PushOutcome::ProviderError, 502, Error::PushFailed),
    ] {
        fake.set(outcome);
        assert_eq!(
            error_of(post_wake(&r, &who, 4, wake_body(5)).await).await,
            (status, code)
        );
    }
    let target = client::target(&who, &client::T, 0);
    let put = send(
        r.server.addr,
        "PUT",
        &target,
        &[token_header(4)],
        Source::Pattern(5),
    )
    .await;
    assert_eq!(put.status, 404, "a wake that was not sent opens nothing");
    assert_eq!(
        error_of(post_wake(&r, &who, 4, vec![1, 2, 3]).await).await,
        (400, Error::BadRequest)
    );
    assert_eq!(
        error_of(post_wake(&r, &who, 4, vec![0; 6000]).await).await,
        (413, Error::TooLarge)
    );
    let bare = send(
        r.server.addr,
        "POST",
        &format!("/v1/wake/{}", mailbox_hex(&who)),
        &[],
        Source::Bytes(wake_body(5)),
    )
    .await;
    assert_eq!(bare.status, 404);
}

#[tokio::test]
async fn without_a_reachable_hf_push_a_wake_is_push_failed() {
    let r = rig(|c| c.push_url = Some("http://127.0.0.1:9/push".into())).await;
    let who = offline(&r, 1).await;
    assert_eq!(
        error_of(post_wake(&r, &who, 4, wake_body(5)).await).await,
        (502, Error::PushFailed)
    );
    let r = rig(|_| {}).await;
    let who = offline(&r, 1).await;
    assert_eq!(
        error_of(post_wake(&r, &who, 4, wake_body(5)).await).await,
        (502, Error::PushFailed)
    );
}

#[tokio::test]
async fn a_put_40_seconds_after_a_wake_still_waits_for_its_get() {
    let fake = fake_push(PushOutcome::Sent).await;
    let url = fake.url.clone();
    let r = rig(|c| {
        c.push_url = Some(url);
        c.limits.pipe_wait_secs = Config::default().limits.pipe_wait_secs;
    })
    .await;
    let who = offline(&r, 1).await;
    assert_eq!(post_wake(&r, &who, 4, wake_body(5)).await.status, 202);
    r.server.time.fetch_add(40, Ordering::Relaxed);
    let (put, get) = put_then_get(&r, &who, 1, 5, &[]).await;
    assert_eq!((put.status, get.status), (200, 200));
}

/// A `PUT` with token 4 and then, once it waits, the `GET` of an offline receiver.
async fn put_then_get(
    r: &Rig,
    who: &MailboxKey,
    n: u64,
    size: u64,
    extra: &[(String, String)],
) -> (client::Resp, client::Resp) {
    let (addr, t) = (r.server.addr, client::target(who, &client::T, n));
    let put = tokio::spawn(async move {
        let h = [token_header(4)];
        send(addr, "PUT", &t, &h, Source::Pattern(size)).await
    });
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let t = client::target(who, &client::T, n);
    let hash = format_hash_header(&ids::token_hash(&client::token(4)));
    let mut h = client::owner(r, who, "GET", &t, extra);
    h.push(("HF-Token-Hash".into(), hash));
    let get = send(addr, "GET", &t, &h, Source::Bytes(vec![])).await;
    (put.await.unwrap(), get)
}
