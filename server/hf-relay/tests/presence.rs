//! Presence (wire.md §8.11).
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

use client::{Source, connected, mailbox_hex, offline, rig, send, token_header};
use hf_crypto::keys::MailboxKey;
use hf_proto::relay::{QuotaStatusHeader, QuotaTier};

async fn head(r: &client::Rig, who: &MailboxKey, token: u8) -> client::Resp {
    let target = format!("/v1/presence/{}", mailbox_hex(who));
    send(
        r.server.addr,
        "HEAD",
        &target,
        &[token_header(token)],
        Source::Bytes(vec![]),
    )
    .await
}

#[tokio::test]
async fn a_live_mailbox_with_the_token_answers_200_with_its_quota() {
    let r = rig(|c| c.limits.free_quota = 1234).await;
    let _dev = connected(&r, 1, &[1]).await;
    let who = MailboxKey::from_seed(&[1; 32]);
    let res = head(&r, &who, 1).await;
    assert_eq!(res.status, 200);
    let s = QuotaStatusHeader::parse(res.header("hf-quota-status").unwrap()).unwrap();
    assert_eq!((s.tier, s.left), (QuotaTier::Free, 1234));
    assert_eq!(s.resets, (common::START / 86400 + 1) * 86400);
}

#[tokio::test]
async fn a_wrong_token_or_an_offline_mailbox_is_404() {
    let r = rig(|_| {}).await;
    let _dev = connected(&r, 1, &[1]).await;
    let who = MailboxKey::from_seed(&[1; 32]);
    let res = head(&r, &who, 2).await;
    assert_eq!((res.status, res.header("hf-quota-status")), (404, None));
    let gone = offline(&r, 3).await;
    assert_eq!(head(&r, &gone, 1).await.status, 404);
    let unknown = MailboxKey::from_seed(&[77; 32]);
    assert_eq!(head(&r, &unknown, 1).await.status, 404);
}
