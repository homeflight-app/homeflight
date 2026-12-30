//! Wake-token and card queries (§8.9).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "pipe_client/mod.rs"]
mod client;
mod common;

use std::time::Duration;

use client::{Rig, Source, connected, mailbox_hex, offline, rig, send, token, token_header};
use common::Device;
use hf_crypto::ids;
use hf_crypto::keys::MailboxKey;
use hf_proto::relay::{LiveToClient, LiveToRelay, QueryKind, QueryReply, hex};
use tokio::task::JoinHandle;

const DEVICE: [u8; 16] = [0xd1; 16];

fn ask(r: &Rig, who: &MailboxKey, path: &str, t: u8) -> JoinHandle<(u16, Vec<u8>)> {
    let target = format!("/v1/{path}/{}?for={}", mailbox_hex(who), hex(&DEVICE));
    let addr = r.server.addr;
    tokio::spawn(async move {
        let res = send(
            addr,
            "GET",
            &target,
            &[token_header(t)],
            Source::Bytes(vec![]),
        )
        .await;
        (res.status, res.body().await)
    })
}

async fn query_of(d: &mut Device) -> hf_proto::relay::RelayQuery {
    match tokio::time::timeout(Duration::from_secs(3), d.recv())
        .await
        .unwrap()
    {
        Some(LiveToClient::Query(q)) => q,
        other => panic!("{other:?}"),
    }
}

fn reply(id: u64, head: Option<Vec<u8>>) -> LiveToRelay {
    LiveToRelay::QueryReply(QueryReply {
        id,
        head,
        ..QueryReply::default()
    })
}

#[tokio::test]
async fn a_wake_token_query_reaches_the_device_and_returns_its_head() {
    let r = rig(|_| {}).await;
    let mut d = connected(&r, 1, &[1]).await;
    let who = MailboxKey::from_seed(&[1; 32]);
    let answer = ask(&r, &who, "wake-token", 1);
    let q = query_of(&mut d).await;
    assert_eq!(q.kind, QueryKind::WakeToken);
    assert_eq!(
        (q.token_hash, q.device),
        (ids::token_hash(&token(1)), DEVICE)
    );
    d.send(&reply(q.id, Some(vec![1, 2, 3, 4]))).await;
    assert_eq!(answer.await.unwrap(), (200, vec![1, 2, 3, 4]));
}

#[tokio::test]
async fn a_card_query_is_kind_2() {
    let r = rig(|_| {}).await;
    let mut d = connected(&r, 1, &[1]).await;
    let answer = ask(&r, &MailboxKey::from_seed(&[1; 32]), "card", 1);
    let q = query_of(&mut d).await;
    assert_eq!(q.kind, QueryKind::Card);
    d.send(&reply(q.id, Some(vec![5; 3000]))).await;
    assert_eq!(answer.await.unwrap(), (200, vec![5; 3000]));
}

#[tokio::test]
async fn no_head_no_answer_and_an_answer_from_another_mailbox_are_404_with_an_empty_body() {
    let r = rig(|c| c.timing.query_secs = 1).await;
    let mut d = connected(&r, 1, &[1]).await;
    let mut other = connected(&r, 2, &[]).await;
    let who = MailboxKey::from_seed(&[1; 32]);
    let answer = ask(&r, &who, "card", 1);
    let q = query_of(&mut d).await;
    d.send(&reply(q.id, None)).await;
    assert_eq!(answer.await.unwrap(), (404, vec![]));
    let answer = ask(&r, &who, "card", 1);
    let q = query_of(&mut d).await;
    other.send(&reply(q.id, Some(vec![9]))).await;
    assert_eq!(
        answer.await.unwrap(),
        (404, vec![]),
        "only the queried mailbox can answer"
    );
    let answer = ask(&r, &who, "wake-token", 1);
    query_of(&mut d).await;
    assert_eq!(
        answer.await.unwrap(),
        (404, vec![]),
        "no reply within the wait"
    );
    assert!(r.server.state.queries.is_empty(), "nothing left waiting");
}

#[tokio::test]
async fn a_bad_token_an_offline_or_unknown_mailbox_or_a_bad_query_string_is_404() {
    let r = rig(|_| {}).await;
    let _d = connected(&r, 1, &[1]).await;
    let who = MailboxKey::from_seed(&[1; 32]);
    assert_eq!(ask(&r, &who, "card", 2).await.unwrap(), (404, vec![]));
    let gone = offline(&r, 3).await;
    assert_eq!(ask(&r, &gone, "card", 1).await.unwrap(), (404, vec![]));
    let unknown = MailboxKey::from_seed(&[77; 32]);
    assert_eq!(
        ask(&r, &unknown, "wake-token", 1).await.unwrap(),
        (404, vec![])
    );
    for target in [
        format!("/v1/card/{}", mailbox_hex(&who)),
        format!("/v1/card/{}?for=zz", mailbox_hex(&who)),
        format!("/v1/card/{}?x=1", mailbox_hex(&who)),
    ] {
        let res = send(
            r.server.addr,
            "GET",
            &target,
            &[token_header(1)],
            Source::Bytes(vec![]),
        )
        .await;
        assert_eq!(res.status, 404, "{target}");
    }
}

#[tokio::test]
async fn at_most_four_queries_wait_for_one_mailbox() {
    let r = rig(|c| c.timing.query_secs = 2).await;
    let mut d = connected(&r, 1, &[1, 2, 3]).await;
    let who = MailboxKey::from_seed(&[1; 32]);
    // Two per token hash, so two tokens fill the mailbox's four places.
    let waiting: Vec<_> = [1, 1, 2, 2].map(|t| ask(&r, &who, "card", t)).into();
    for _ in 0..4 {
        query_of(&mut d).await;
    }
    let fifth = ask(&r, &who, "card", 3).await.unwrap();
    assert_eq!(fifth.0, 429);
    let error = hf_proto::relay::RelayError::decode(&fifth.1).unwrap();
    assert_eq!(error.code, hf_proto::Error::RateLimited);
    for w in waiting {
        assert_eq!(w.await.unwrap().0, 404);
    }
}
