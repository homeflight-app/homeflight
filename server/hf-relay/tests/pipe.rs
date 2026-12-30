//! The pipe (wire.md §8.6): either order of `PUT` and `GET`, waits, and the answers before the body.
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

use client::{
    Resp, Rig, Source, T, connected, offline, owner, pattern, put_headers, rig, send, target,
};
use hf_crypto::ids;
use hf_crypto::keys::{MailboxKey, Signer};
use hf_proto::relay::{LiveToClient, format_hash_header};
use tokio::task::JoinHandle;

fn put(
    rig: &Rig,
    who: &MailboxKey,
    headers: Vec<(String, String)>,
    n: u64,
    body: Source,
) -> JoinHandle<Resp> {
    let (addr, target) = (rig.server.addr, target(who, &T, n));
    tokio::spawn(async move { send(addr, "PUT", &target, &headers, body).await })
}

async fn get(rig: &Rig, who: &MailboxKey, extra: &[(String, String)], n: u64) -> Resp {
    let t = target(who, &T, n);
    send(
        rig.server.addr,
        "GET",
        &t,
        &owner(rig, who, "GET", &t, extra),
        Source::Bytes(vec![]),
    )
    .await
}

#[tokio::test]
async fn put_first_the_receiver_gets_an_offer_then_the_object() {
    let r = rig(|_| {}).await;
    let mut dev = connected(&r, 1, &[1]).await;
    let who = MailboxKey::from_seed(&[1; 32]);
    let body = pattern(300_000, 0);
    let p = put(
        &r,
        &who,
        put_headers(1, &[]),
        3,
        Source::Bytes(body.clone()),
    );
    let Some(LiveToClient::PipeOffer(offer)) = dev.recv().await else {
        panic!("no pipe-offer")
    };
    assert_eq!((offer.transfer, offer.n, offer.length), (T, 3, 300_000));
    assert_eq!(offer.token_hash, ids::token_hash(&client::token(1)));
    let g = get(&r, &who, &[], 3).await;
    assert_eq!(g.status, 200);
    assert_eq!(g.header("content-length"), Some("300000"));
    assert_eq!(g.body().await, body);
    assert_eq!(p.await.unwrap().status, 200);
}

#[tokio::test]
async fn get_first_an_offline_receiver_proves_the_token_hash() {
    let r = rig(|_| {}).await;
    let who = offline(&r, 2).await;
    let hash = ids::token_hash(&client::token(9));
    let extra = [("HF-Token-Hash".to_owned(), format_hash_header(&hash))];
    let (r2, who2) = (r.server.addr, MailboxKey::from_seed(&[2; 32]));
    let t = target(&who, &T, 0);
    let headers = owner(&r, &who, "GET", &t, &extra);
    let g = tokio::spawn(async move { send(r2, "GET", &t, &headers, Source::Bytes(vec![])).await });
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let body = pattern(1000, 5);
    let p = put(
        &r,
        &who2,
        put_headers(9, &[]),
        0,
        Source::Bytes(body.clone()),
    )
    .await
    .unwrap();
    assert_eq!(p.status, 200);
    let g = g.await.unwrap();
    assert_eq!(g.status, 200);
    assert_eq!(g.body().await, body);
}

#[tokio::test]
async fn a_put_without_a_get_is_409() {
    let r = rig(|_| {}).await;
    let _dev = connected(&r, 1, &[1]).await;
    let who = MailboxKey::from_seed(&[1; 32]);
    let p = put(&r, &who, put_headers(1, &[]), 0, Source::Bytes(vec![1; 10]))
        .await
        .unwrap();
    assert_eq!(p.status, 409);
}

#[tokio::test]
async fn a_get_without_a_put_is_404_and_leaves_nothing_behind() {
    let r = rig(|_| {}).await;
    let _dev = connected(&r, 1, &[1]).await;
    let who = MailboxKey::from_seed(&[1; 32]);
    let g = get(&r, &who, &[], 0).await;
    assert_eq!(g.status, 404);
    assert!(r.server.state.hub.is_empty());
}

#[tokio::test]
async fn an_unknown_token_is_404_with_an_empty_body() {
    let r = rig(|_| {}).await;
    let _dev = connected(&r, 1, &[1]).await;
    let who = MailboxKey::from_seed(&[1; 32]);
    let p = put(&r, &who, put_headers(2, &[]), 0, Source::Bytes(vec![1; 10]))
        .await
        .unwrap();
    assert_eq!(p.status, 404);
    assert_eq!(p.header("content-length"), Some("0"));
    // a mailbox that is not connected answers the same
    let gone = offline(&r, 4).await;
    let p = put(
        &r,
        &gone,
        put_headers(1, &[]),
        0,
        Source::Bytes(vec![1; 10]),
    )
    .await
    .unwrap();
    assert_eq!(p.status, 404);
}

#[tokio::test]
async fn too_large_is_413_before_the_body() {
    let r = rig(|c| {
        c.dev = true;
        c.limits.pipe_object_max = 1000;
    })
    .await;
    let _dev = connected(&r, 1, &[1]).await;
    let who = MailboxKey::from_seed(&[1; 32]);
    let p = put(
        &r,
        &who,
        put_headers(1, &[]),
        0,
        Source::Bytes(vec![1; 1001]),
    )
    .await
    .unwrap();
    assert_eq!(p.status, 413);
}

#[tokio::test]
async fn the_get_going_away_ends_the_put_with_502() {
    let r = rig(|_| {}).await;
    let _dev = connected(&r, 1, &[1]).await;
    let who = MailboxKey::from_seed(&[1; 32]);
    let p = put(&r, &who, put_headers(1, &[]), 1, Source::Pattern(12 << 20));
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let g = get(&r, &who, &[], 1).await;
    assert_eq!(g.status, 200);
    drop(g);
    assert_eq!(p.await.unwrap().status, 502);
}

#[tokio::test]
async fn a_get_for_a_mailbox_that_is_not_registered_is_404_and_a_bad_signature_401() {
    let r = rig(|_| {}).await;
    let stranger = MailboxKey::from_seed(&[8; 32]);
    assert_eq!(get(&r, &stranger, &[], 0).await.status, 404);
    let _dev = connected(&r, 1, &[1]).await;
    let who = MailboxKey::from_seed(&[1; 32]);
    let t = target(&who, &T, 0);
    let mut h = owner(&r, &who, "GET", &t, &[]);
    h.retain(|(k, _)| k != "HF-Sig");
    h.push(("HF-Sig".into(), "A".repeat(86)));
    let g = send(r.server.addr, "GET", &t, &h, Source::Bytes(vec![])).await;
    assert_eq!(g.status, 401);
    let _ = who.public();
}
