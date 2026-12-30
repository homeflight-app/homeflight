//! Watch (§8.7) and wake (§8.8): every answer and reject path, and what reaches `hf-push`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "pipe_client/mod.rs"]
mod client;
mod common;
#[path = "fake_push/mod.rs"]
mod push;

use std::sync::atomic::Ordering;
use std::time::Duration;

use client::{Rig, Source, connected, mailbox_hex, offline, rig, send, token, token_header};
use hf_crypto::ids;
use hf_crypto::keys::MailboxKey;
use hf_proto::Error;
use hf_proto::push::PushOutcome;
use hf_proto::relay::{RelayError, WatchCreated, WatchRequest};
use push::{FakePush, fake_push, wake_token};

const WEEK: u64 = 7 * 24 * 3600;

async fn settle() {
    tokio::time::sleep(Duration::from_millis(200)).await;
}

async fn with_push(outcome: PushOutcome) -> (Rig, FakePush) {
    let fake = fake_push(outcome).await;
    let url = fake.url.clone();
    (rig(|c| c.push_url = Some(url)).await, fake)
}

fn watch_body(expires: u64, tag: u8) -> Vec<u8> {
    WatchRequest {
        expires,
        token: Some(wake_token(tag)),
        notice: Some(vec![9; 20]),
        ..WatchRequest::default()
    }
    .encode()
}

async fn post_watch(r: &Rig, who: &MailboxKey, t: u8, body: Vec<u8>) -> client::Resp {
    let target = format!("/v1/watch/{}", mailbox_hex(who));
    send(
        r.server.addr,
        "POST",
        &target,
        &[token_header(t)],
        Source::Bytes(body),
    )
    .await
}

async fn error_of(res: client::Resp) -> (u16, Error) {
    let status = res.status;
    (status, RelayError::decode(&res.body().await).unwrap().code)
}

#[tokio::test]
async fn a_watch_is_accepted_clamped_and_fires_when_the_mailbox_registers_the_token() {
    let (r, fake) = with_push(PushOutcome::Sent).await;
    let who = offline(&r, 1).await;
    let far = common::START + 30 * 24 * 3600;
    let res = post_watch(&r, &who, 1, watch_body(far, 5)).await;
    assert_eq!(res.status, 202);
    let created = WatchCreated::decode(&res.body().await).unwrap();
    assert_eq!(created.expires, common::START + WEEK);
    assert_eq!(r.server.state.watches.len(), 1);
    assert_eq!(fake.count(), 0, "nothing fires while the mailbox is away");
    let _dev = connected(&r, 1, &[1]).await;
    settle().await;
    let seen = fake.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].token, wake_token(5));
    assert_eq!(seen[0].notice, Some(vec![9; 20]));
    assert_eq!(seen[0].mailbox, None, "a watch names no mailbox (§11.3)");
    assert!(
        r.server.state.watches.is_empty(),
        "outcome 1 deletes the watch"
    );
}

#[tokio::test]
async fn a_watch_on_a_token_registered_later_fires_on_the_tokens_message() {
    let (r, fake) = with_push(PushOutcome::Sent).await;
    let mut dev = connected(&r, 1, &[]).await;
    let who = MailboxKey::from_seed(&[1; 32]);
    // The mailbox is live without the token: the watch is accepted all the same.
    assert_eq!(
        post_watch(&r, &who, 2, watch_body(common::START + 100, 5))
            .await
            .status,
        202
    );
    settle().await;
    assert_eq!(fake.count(), 0);
    dev.send(&hf_proto::relay::LiveToRelay::Tokens(
        hf_proto::relay::TokenUpdate {
            add: vec![ids::token_hash(&token(2))],
            ..Default::default()
        },
    ))
    .await;
    settle().await;
    assert_eq!(fake.count(), 1);
}

#[tokio::test]
async fn rate_limited_and_provider_errors_keep_the_watch_and_retry_every_ten_minutes() {
    let (r, fake) = with_push(PushOutcome::RateLimited).await;
    let who = offline(&r, 1).await;
    assert_eq!(
        post_watch(&r, &who, 1, watch_body(common::START + 3000, 5))
            .await
            .status,
        202
    );
    for (outcome, advance, pushes) in [
        (PushOutcome::RateLimited, 0, 1),
        (PushOutcome::ProviderError, 100, 1),
        (PushOutcome::ProviderError, 600, 2),
        (PushOutcome::Sent, 600, 3),
    ] {
        fake.set(outcome);
        r.server.time.fetch_add(advance, Ordering::Relaxed);
        drop(connected(&r, 1, &[1]).await);
        settle().await;
        assert_eq!(fake.count(), pushes, "{outcome:?} after {advance} s");
    }
    assert!(r.server.state.watches.is_empty());
}

#[tokio::test]
async fn outcomes_that_no_retry_changes_delete_the_watch() {
    for outcome in [
        PushOutcome::Expired,
        PushOutcome::Undecryptable,
        PushOutcome::WrongUse,
    ] {
        let (r, fake) = with_push(outcome).await;
        let who = offline(&r, 1).await;
        post_watch(&r, &who, 1, watch_body(common::START + 100, 5)).await;
        let _dev = connected(&r, 1, &[1]).await;
        settle().await;
        assert_eq!(
            (fake.count(), r.server.state.watches.len()),
            (1, 0),
            "{outcome:?}"
        );
    }
}

#[tokio::test]
async fn a_watch_that_expired_does_not_fire() {
    let (r, fake) = with_push(PushOutcome::Sent).await;
    let who = offline(&r, 1).await;
    post_watch(&r, &who, 1, watch_body(common::START + 100, 5)).await;
    r.server.time.fetch_add(101, Ordering::Relaxed);
    let _dev = connected(&r, 1, &[1]).await;
    settle().await;
    assert_eq!(fake.count(), 0);
    r.server.state.sweep();
    assert!(r.server.state.watches.is_empty());
}

#[tokio::test]
async fn every_watch_reject_has_its_code() {
    let (r, _fake) = with_push(PushOutcome::Sent).await;
    let who = offline(&r, 1).await;
    let ok = watch_body(common::START + 100, 5);
    // No token, a malformed token: 404, empty.
    let target = format!("/v1/watch/{}", mailbox_hex(&who));
    let bare = send(
        r.server.addr,
        "POST",
        &target,
        &[],
        Source::Bytes(ok.clone()),
    )
    .await;
    assert_eq!((bare.status, bare.body().await.len()), (404, 0));
    let bad = [("HF-Token".to_owned(), "***".to_owned())];
    assert_eq!(
        send(
            r.server.addr,
            "POST",
            &target,
            &bad,
            Source::Bytes(ok.clone())
        )
        .await
        .status,
        404
    );
    // A live mailbox that does not know the token accepts the watch like an offline one.
    let _dev = connected(&r, 1, &[1]).await;
    assert_eq!(post_watch(&r, &who, 9, ok.clone()).await.status, 202);
    // Bad CBOR, a watch without its token, an end in the past, a body over the cap.
    assert_eq!(
        error_of(post_watch(&r, &who, 1, vec![0xff; 8]).await).await,
        (400, Error::BadRequest)
    );
    let no_token = WatchRequest {
        expires: common::START + 100,
        ..WatchRequest::default()
    }
    .encode();
    assert_eq!(
        error_of(post_watch(&r, &who, 1, no_token).await).await,
        (400, Error::BadRequest)
    );
    let late = watch_body(common::START, 5);
    assert_eq!(
        error_of(post_watch(&r, &who, 1, late).await).await,
        (410, Error::Expired)
    );
    let huge = vec![0; 6000];
    assert_eq!(
        error_of(post_watch(&r, &who, 1, huge).await).await,
        (413, Error::TooLarge)
    );
    // A path that is not a mailbox.
    let res = send(
        r.server.addr,
        "POST",
        "/v1/watch/zz",
        &[token_header(1)],
        Source::Bytes(ok),
    )
    .await;
    assert_eq!(res.status, 404);
}

#[tokio::test]
async fn watch_limits_are_16_per_token_hash_and_the_same_watch_replaces_itself() {
    let (r, _fake) = with_push(PushOutcome::Sent).await;
    let who = offline(&r, 1).await;
    for tag in 0..16 {
        assert_eq!(
            post_watch(&r, &who, 1, watch_body(common::START + 100, tag))
                .await
                .status,
            202
        );
    }
    let again = post_watch(&r, &who, 1, watch_body(common::START + 200, 3)).await;
    assert_eq!(again.status, 202, "the same token replaces its watch");
    assert_eq!(r.server.state.watches.len(), 16);
    let over = post_watch(&r, &who, 1, watch_body(common::START + 100, 99)).await;
    assert_eq!(error_of(over).await, (429, Error::RateLimited));
}

#[test]
fn a_full_table_evicts_from_the_ip_with_most_watches_and_never_for_its_own_ip() {
    use hf_proto::common::Hash32;
    use hf_relay::watches::{NewWatch, Watches};
    let new = |ip: u8, n: u8| NewWatch {
        mailbox: [1; 16],
        hash: [n; 32] as Hash32,
        token: wake_token(n),
        notice: None,
        expires: common::START + 100,
        ip: [ip; 16],
        subscriber: [ip; 16],
    };
    let w = Watches::new(4);
    for n in 0..3 {
        w.add(new(1, n)).unwrap();
    }
    w.add(new(2, 10)).unwrap();
    assert_eq!(w.len(), 4);
    assert_eq!(
        w.add(new(1, 30)).unwrap_err(),
        Error::RateLimited,
        "IP 1 holds the most"
    );
    w.add(new(2, 11)).unwrap();
    assert_eq!(w.len(), 4, "IP 1 held the most: its oldest went");
    assert_eq!(
        w.due(&[1; 16], &[[0; 32]], common::START).len(),
        0,
        "its first watch is gone"
    );
    assert_eq!(w.due(&[1; 16], &[[1; 32]], common::START).len(), 1);
    // Per IPv6 prefix: 64.
    let w = Watches::new(1000);
    for n in 0..64 {
        w.add(NewWatch {
            hash: [n; 32],
            subscriber: [8; 16],
            ..new(7, 0)
        })
        .unwrap();
    }
    assert_eq!(
        w.add(NewWatch {
            hash: [200; 32],
            subscriber: [8; 16],
            ..new(7, 0)
        })
        .unwrap_err(),
        Error::RateLimited
    );
}
