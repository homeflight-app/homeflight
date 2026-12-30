//! What the relay refuses over HTTP, and what its answers must not tell.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "pipe_client/mod.rs"]
mod client;
mod common;
#[path = "fake_push/mod.rs"]
mod push;

use std::time::Duration;

use client::{
    Rig, Source, connected, mailbox_hex, offline, rig, send, target, token, token_header,
};
use common::Device;
use hf_crypto::ids;
use hf_crypto::keys::{MailboxKey, Signer};
use hf_proto::push::PushOutcome;
use hf_proto::relay::{LiveToClient, WakeRequest, WatchCreated, hex};
use push::{fake_push, wake_token};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

fn watch_body(tag: u8) -> Vec<u8> {
    hf_proto::relay::WatchRequest {
        expires: common::START + 100,
        token: Some(wake_token(tag)),
        ..Default::default()
    }
    .encode()
}

#[tokio::test]
async fn a_watch_answers_alike_whether_the_mailbox_is_live_and_the_token_good_or_not() {
    let r = rig(|_| {}).await;
    let _live = connected(&r, 1, &[1]).await;
    let (live, gone) = (MailboxKey::from_seed(&[1; 32]), offline(&r, 2).await);
    let unknown = MailboxKey::from_seed(&[3; 32]);
    let mut seen = Vec::new();
    for (i, (who, t)) in [(&live, 9), (&live, 1), (&gone, 9), (&unknown, 9)]
        .iter()
        .enumerate()
    {
        let path = format!("/v1/watch/{}", mailbox_hex(who));
        let headers = [token_header(*t)];
        let res = send(
            r.server.addr,
            "POST",
            &path,
            &headers,
            Source::Bytes(watch_body(u8::try_from(i).unwrap())),
        )
        .await;
        let (status, kind) = (res.status, res.header("content-type").map(str::to_owned));
        let body = res.body().await;
        let created = WatchCreated::decode(&body).unwrap();
        seen.push((status, kind, body.len(), created.expires));
    }
    eprintln!("live+wrong, live+good, offline, unknown: {seen:?}");
    assert!(seen.iter().all(|s| *s == seen[0]), "{seen:?}");
    assert_eq!(seen[0].0, 202);
}

async fn pair(r: &Rig, path: &str) -> Result<(), String> {
    let url = format!("ws://{}/v1/pair/{path}", r.server.addr);
    tokio_tungstenite::connect_async(url)
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[tokio::test]
async fn joins_to_codes_count_against_the_pairing_limit() {
    let r = rig(|c| {
        c.limits.pair_per_ip_hour = 3;
        c.limits.connections_per_ip = 1000;
    })
    .await;
    let url = format!("ws://{}/v1/pair/code", r.server.addr);
    let (mut inviter, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    let held = match futures_util::StreamExt::next(&mut inviter).await {
        Some(Ok(tokio_tungstenite::tungstenite::Message::Binary(b))) => {
            match hf_proto::pairing::PairRelayFrame::decode(&b).unwrap() {
                hf_proto::pairing::PairRelayFrame::Allocated { nameplate, .. } => nameplate,
                other => panic!("{other:?}"),
            }
        }
        other => panic!("{other:?}"),
    };
    let free: Vec<String> = (0..1000)
        .map(|n| format!("{n:03}"))
        .filter(|n| *n != held)
        .collect();
    // Failed guesses spend their own limit, so the real code still joins; allocations and joins together
    // then reach the 3 an hour, and the next one is refused before any upgrade.
    for guess in &free[..2] {
        assert!(pair(&r, guess).await.unwrap_err().contains("404"));
    }
    assert!(pair(&r, &held).await.is_ok());
    let code_url = format!("ws://{}/v1/pair/code", r.server.addr);
    tokio_tungstenite::connect_async(&code_url).await.unwrap();
    let refused = tokio_tungstenite::connect_async(&code_url)
        .await
        .unwrap_err()
        .to_string();
    assert!(refused.contains("429"), "{refused}");
    // At the defaults: 30 joins at once from one /64, then one every 120 s: the 1000 codes take
    // 30 + 970 x 120 s = 32.3 hours.
    let defaults = hf_relay::config::Config::default().limits;
    let limits = hf_relay::limits::Limits::new(&defaults);
    let ip = "2001:db8:1:2::7".parse().unwrap();
    let burst = (0..1000)
        .filter(|_| limits.check_pair(ip, common::START).is_ok())
        .count();
    assert_eq!((defaults.pair_per_ip_hour, burst), (30, 30));
}

fn card(r: &Rig, who: &MailboxKey, t: u8) -> tokio::task::JoinHandle<u16> {
    let path = format!("/v1/card/{}?for={}", mailbox_hex(who), hex(&[0xd1; 16]));
    let addr = r.server.addr;
    tokio::spawn(async move {
        send(
            addr,
            "GET",
            &path,
            &[token_header(t)],
            Source::Bytes(vec![]),
        )
        .await
        .status
    })
}

async fn query_id(d: &mut Device) -> u64 {
    match tokio::time::timeout(Duration::from_secs(3), d.recv())
        .await
        .unwrap()
    {
        Some(LiveToClient::Query(q)) => q.id,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn two_queries_per_token_32_per_prefix_and_random_ids() {
    let r = rig(|c| c.timing.query_secs = 30).await;
    let mut devices = Vec::new();
    for seed in 1..=9u8 {
        devices.push(connected(&r, seed, &[1, 2, 3]).await);
    }
    let key = |seed: u8| MailboxKey::from_seed(&[seed; 32]);
    let mut waiting = vec![card(&r, &key(1), 1), card(&r, &key(1), 1)];
    let ids = [
        query_id(&mut devices[0]).await,
        query_id(&mut devices[0]).await,
    ];
    assert_ne!(ids[1], ids[0].wrapping_add(1), "ids are not a counter");
    assert_eq!(
        card(&r, &key(1), 1).await.unwrap(),
        429,
        "a third for one token"
    );
    waiting.extend([card(&r, &key(1), 2), card(&r, &key(1), 3)]);
    for seed in 2..=8u8 {
        waiting.extend([2, 2, 3, 3].map(|t| card(&r, &key(seed), t)));
    }
    let queries = &r.server.state.queries;
    for _ in 0..500 {
        if queries.len() == 32 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(queries.len(), 32, "4 for each of 8 mailboxes");
    assert_eq!(
        card(&r, &key(9), 1).await.unwrap(),
        429,
        "a 33rd from one prefix"
    );
    for w in waiting {
        w.abort();
    }
}

async fn raw(r: &Rig, head: &str) -> (std::time::Instant, String) {
    let mut s = TcpStream::connect(r.server.addr).await.unwrap();
    s.write_all(head.as_bytes()).await.unwrap();
    let start = std::time::Instant::now();
    let mut buf = vec![0; 512];
    let n = tokio::time::timeout(Duration::from_secs(5), s.read(&mut buf))
        .await
        .unwrap()
        .unwrap();
    (start, String::from_utf8_lossy(&buf[..n]).into_owned())
}

#[tokio::test]
async fn a_body_that_never_arrives_is_refused_and_mailbox_caps_come_before_the_body() {
    let r = rig(|c| {
        c.timing.send_secs = 1;
        c.mailbox.enabled = true;
        c.mailbox.per_mailbox_bytes = 1000;
    })
    .await;
    let _d = connected(&r, 1, &[1]).await;
    let who = MailboxKey::from_seed(&[1; 32]);
    let (name, value) = token_header(1);
    let head = |method: &str, path: String, len: u64| {
        format!(
            "{method} {path} HTTP/1.1\r\nHost: relay.test\r\n{name}: {value}\r\nContent-Length: {len}\r\n\r\n"
        )
    };
    let (start, answer) = raw(
        &r,
        &head("POST", format!("/v1/watch/{}", mailbox_hex(&who)), 100),
    )
    .await;
    assert!(answer.starts_with("HTTP/1.1 400"), "{answer}");
    eprintln!(
        "a watch body that never came was refused after {:?}",
        start.elapsed()
    );
    let path = format!("/v1/mailbox/{}/{}/0", mailbox_hex(&who), hex(&[7; 16]));
    let (start, answer) = raw(&r, &head("PUT", path, 5000)).await;
    assert!(answer.starts_with("HTTP/1.1 507"), "{answer}");
    assert!(
        start.elapsed() < Duration::from_millis(500),
        "judged before the body"
    );
}

#[tokio::test]
async fn a_full_woken_table_keeps_the_newest_wake() {
    let fake = fake_push(PushOutcome::Sent).await;
    let url = fake.url.clone();
    let r = rig(|c| {
        c.push_url = Some(url);
        c.limits.max_tracked = 1;
    })
    .await;
    let who = offline(&r, 1).await;
    for t in [4, 5] {
        let body = WakeRequest {
            token: wake_token(t),
            ..WakeRequest::default()
        }
        .encode();
        let path = format!("/v1/wake/{}", mailbox_hex(&who));
        assert_eq!(
            send(
                r.server.addr,
                "POST",
                &path,
                &[token_header(t)],
                Source::Bytes(body)
            )
            .await
            .status,
            202
        );
    }
    let put = send(
        r.server.addr,
        "PUT",
        &target(&who, &client::T, 0),
        &[token_header(5)],
        Source::Bytes(vec![1]),
    )
    .await;
    assert_eq!(put.status, 409, "admitted after its wake, nobody receiving");
}

#[tokio::test]
async fn an_ignored_frame_counts_against_the_frame_limit() {
    let r = rig(|c| c.limits.mailbox_per_second = 1).await;
    let mut d = connected(&r, 1, &[]).await;
    for _ in 0..8 {
        // Types 9, reserved, and 13, of a later version.
        d.send_raw(&[0x82, 0x09, 0xa0]).await;
        d.send_raw(&[0x82, 0x0d, 0xa0]).await;
    }
    let answer = tokio::time::timeout(Duration::from_secs(2), d.recv()).await;
    assert!(
        matches!(&answer, Ok(Some(LiveToClient::Error(e))) if e.code == hf_proto::Error::RateLimited),
        "{answer:?}"
    );
}

#[tokio::test]
async fn a_replaced_connection_leaves_the_new_ones_tokens() {
    let r = rig(|_| {}).await;
    let state = &r.server.state;
    let id = ids::mailbox_id(&MailboxKey::from_seed(&[1; 32]).public());
    let (t1, t2) = (ids::token_hash(&token(1)), ids::token_hash(&token(2)));
    let first = connected(&r, 1, &[1]).await;
    let mut second = Device::connect(&r.server, MailboxKey::from_seed(&[1; 32])).await;
    let mut hello = second.hello(None);
    hello.token_hashes = Some(vec![t2]);
    second.send_hello(hello).await;
    assert!(second.recv().await.is_some(), "welcome");
    drop(first);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(state.token_live(&id, &t2));
    assert!(!state.token_live(&id, &t1));
}
