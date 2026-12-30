//! How old the signature of an owner request may be (wire.md §8.3): only a pipe `GET` may be late.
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

use client::{Rig, Source, T, mailbox_hex, offline, rig, send, target, token, token_header};
use hf_crypto::keys::MailboxKey;
use hf_crypto::{ids, kdf};
use hf_proto::relay::format_hash_header;

/// The status of a `method` request to `target` signed `ahead` seconds from the relay's clock.
async fn signed(r: &Rig, who: &MailboxKey, method: &str, target: &str, ahead: i64) -> u16 {
    let time = client::now(r).checked_add_signed(ahead).unwrap();
    let auth = who.sign_owner_request(method, target, common::ORIGIN, time, &kdf::hash(b""));
    let mut headers: Vec<_> = auth
        .headers()
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect();
    let hash = ids::token_hash(&token(9));
    headers.push(("HF-Token-Hash".to_owned(), format_hash_header(&hash)));
    let body = Source::Bytes(vec![]);
    send(r.server.addr, method, target, &headers, body)
        .await
        .status
}

#[tokio::test]
async fn a_pipe_get_signed_9_minutes_ago_is_served() {
    let r = rig(|c| c.limits.pipe_wait_secs = 5).await;
    let who = offline(&r, 2).await;
    let t = target(&who, &T, 1);
    let (addr, put_target) = (r.server.addr, t.clone());
    let put = tokio::spawn(async move {
        // Until the `GET` waits, the relay does not know the token.
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            let body = Source::Bytes(vec![1; 10]);
            let answer = send(addr, "PUT", &put_target, &[token_header(9)], body).await;
            if answer.status != 404 {
                return answer.status;
            }
        }
    });
    assert_eq!(signed(&r, &who, "GET", &t, -540).await, 200);
    assert_eq!(put.await.unwrap(), 200);
}

#[tokio::test]
async fn a_pipe_get_too_old_or_from_the_future_is_refused() {
    let r = rig(|_| {}).await;
    let who = offline(&r, 2).await;
    let t = target(&who, &T, 1);
    assert_eq!(signed(&r, &who, "GET", &t, -660).await, 401);
    assert_eq!(signed(&r, &who, "GET", &t, 120).await, 401);
}

#[tokio::test]
async fn other_owner_requests_stay_at_60_seconds() {
    let r = rig(|c| c.mailbox.enabled = true).await;
    let who = offline(&r, 2).await;
    let list = format!("/v1/mailbox/{}", mailbox_hex(&who));
    let transfer: String = T.iter().map(|b| format!("{b:02x}")).collect();
    let one = format!("{list}/{transfer}");
    assert_eq!(signed(&r, &who, "GET", &list, -120).await, 401);
    assert_eq!(signed(&r, &who, "DELETE", &one, -120).await, 401);
}
