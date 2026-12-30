//! Unsigned owner requests never spend the owner's limits or close its live connection.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::many_single_char_names,
    clippy::format_collect
)]

#[path = "pipe_client/mod.rs"]
mod client;
mod common;

use std::time::{Duration, Instant};

use client::{Source, T, connected, owner, put_headers, rig, send, target};
use hf_crypto::keys::MailboxKey;
use hf_proto::relay::{LiveToRelay, TokenUpdate};

const SIZE: u64 = 3 << 20;

async fn transfer(r: &client::Rig) -> Duration {
    let _dev = connected(r, 1, &[1]).await;
    let who = MailboxKey::from_seed(&[1; 32]);
    let target = target(&who, &T, 1);
    let start = Instant::now();
    let put = {
        let (addr, target) = (r.server.addr, target.clone());
        tokio::spawn(async move {
            send(
                addr,
                "PUT",
                &target,
                &put_headers(1, &[]),
                Source::Pattern(SIZE),
            )
            .await
        })
    };
    let get = send(
        r.server.addr,
        "GET",
        &target,
        &owner(r, &who, "GET", &target, &[]),
        Source::Bytes(vec![]),
    )
    .await;
    assert_eq!(get.status, 200);
    let (count, _) = get.drain().await;
    assert_eq!(count, SIZE);
    assert_eq!(put.await.unwrap().status, 200);
    start.elapsed()
}

#[tokio::test]
async fn a_capped_pipe_takes_at_least_the_expected_time() {
    let r = rig(|c| {
        c.limits.pipe_bytes_per_second = 1 << 20;
        c.limits.pipe_wait_secs = 30;
    })
    .await;
    let elapsed = transfer(&r).await;
    assert!(
        elapsed >= Duration::from_secs(2),
        "3 MiB at 1 MiB/s took {elapsed:?}"
    );
}

#[tokio::test]
async fn an_uncapped_pipe_is_not_slowed() {
    let r = rig(|c| c.limits.pipe_wait_secs = 30).await;
    let elapsed = transfer(&r).await;
    assert!(
        elapsed < Duration::from_secs(1),
        "uncapped 3 MiB took {elapsed:?}"
    );
}

#[test]
fn the_hourly_line_has_no_identifier() {
    let counters = hf_relay::counters::Counters::default();
    counters.add_pipe(1234);
    counters.add_control(56);
    assert_eq!(
        counters.take_line(),
        "counters pipe_bytes=1234 control_bytes=56"
    );
    assert_eq!(
        counters.take_line(),
        "counters pipe_bytes=0 control_bytes=0"
    );
}

#[tokio::test]
async fn unsigned_requests_cannot_drain_the_limit_or_close_the_live_connection() {
    let r = rig(|c| c.limits.mailbox_per_second = 2).await;
    let mut dev = connected(&r, 1, &[1]).await;
    let who = MailboxKey::from_seed(&[1; 32]);
    let t = target(&who, &T, 0);
    for _ in 0..100 {
        let res = send(r.server.addr, "GET", &t, &[], Source::Bytes(vec![])).await;
        assert_eq!(res.status, 400, "unsigned: bad-request, not rate-limited");
    }
    // The live connection still takes frames: the limit is untouched.
    let update = TokenUpdate {
        add: vec![[7; 32]],
        ..TokenUpdate::default()
    };
    dev.send(&LiveToRelay::Tokens(update)).await;
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let id = hf_crypto::ids::mailbox_id(&hf_crypto::keys::Signer::public(&who));
    assert_eq!(r.server.state.token_count(&id), 2);
    // And a signed owner request is judged on its own, not refused.
    let res = send(
        r.server.addr,
        "GET",
        &t,
        &owner(&r, &who, "GET", &t, &[]),
        Source::Bytes(vec![]),
    )
    .await;
    assert_eq!(res.status, 404);
}

#[tokio::test]
async fn signed_owner_requests_have_their_own_bucket() {
    let r = rig(|c| c.limits.mailbox_per_second = 2).await;
    let mut dev = connected(&r, 1, &[1]).await;
    let who = MailboxKey::from_seed(&[1; 32]);
    let t = target(&who, &T, 0);
    let mut limited = false;
    for _ in 0..30 {
        let h = owner(&r, &who, "GET", &t, &[("HF-Token-Hash".into(), "x".into())]);
        limited |= send(r.server.addr, "GET", &t, &h, Source::Bytes(vec![]))
            .await
            .status
            == 429;
    }
    assert!(limited, "owner requests are limited");
    let update = TokenUpdate {
        add: vec![[8; 32]],
        ..TokenUpdate::default()
    };
    dev.send(&LiveToRelay::Tokens(update)).await;
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let id = hf_crypto::ids::mailbox_id(&hf_crypto::keys::Signer::public(&who));
    assert_eq!(r.server.state.token_count(&id), 2);
}
