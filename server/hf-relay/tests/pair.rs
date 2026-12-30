//! The pairing channel (§8.14, §9.3): one-use nameplates, two participants, opaque frames, timeouts.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "pipe_client/mod.rs"]
mod client;
mod common;
#[path = "fake_push/mod.rs"]
mod push;

use std::sync::atomic::Ordering;
use std::time::Duration;

use client::Source;
use common::{Server, config, start};
use futures_util::{SinkExt, StreamExt};
use hf_proto::Error;
use hf_proto::pairing::PairRelayFrame;
use hf_proto::push::PushOutcome;
use hf_proto::relay::{RelayError, WatchCreated, WatchRequest};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

async fn open(s: &Server, path: &str) -> Result<Ws, tokio_tungstenite::tungstenite::Error> {
    let url = format!("ws://{}/v1/pair/{path}", s.addr);
    tokio_tungstenite::connect_async(url).await.map(|c| c.0)
}

/// Opens a channel with the watch's `HF-Token` header.
async fn open_with(s: &Server, path: &str, token: u8) -> Ws {
    let url = format!("ws://{}/v1/pair/{path}", s.addr);
    let mut req = url.into_client_request().unwrap();
    let (_, v) = client::token_header(token);
    req.headers_mut().insert("HF-Token", v.parse().unwrap());
    tokio_tungstenite::connect_async(req).await.unwrap().0
}

async fn frame(ws: &mut Ws) -> Option<PairRelayFrame> {
    loop {
        let next = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .unwrap();
        match next? {
            Ok(Message::Binary(b)) => return Some(PairRelayFrame::decode(&b).unwrap()),
            Ok(Message::Close(_)) | Err(_) => return None,
            Ok(_) => {}
        }
    }
}

async fn closed_with(ws: &mut Ws) -> Error {
    match frame(ws).await {
        Some(PairRelayFrame::Closed { code, .. }) => code,
        other => panic!("{other:?}"),
    }
}

fn busy() -> hf_relay::config::Config {
    let mut c = config();
    c.limits.ip_per_second = 10_000;
    c.limits.connections_per_ip = 10_000;
    c.limits.pair_per_ip_hour = 10_000;
    c
}

/// An inviter with its code nameplate.
async fn inviter(s: &Server) -> (Ws, String) {
    let mut ws = open(s, "code").await.unwrap();
    match frame(&mut ws).await {
        Some(PairRelayFrame::Allocated {
            nameplate, expires, ..
        }) => {
            assert_eq!(nameplate.len(), 3);
            assert!(nameplate.bytes().all(|b| b.is_ascii_digit()));
            assert_eq!(expires, common::START + s.state.config.timing.pair_secs);
            (ws, nameplate)
        }
        other => panic!("{other:?}"),
    }
}

async fn send(ws: &mut Ws, bytes: Vec<u8>) {
    ws.send(Message::Binary(bytes.into())).await.unwrap();
}

async fn paired(s: &Server) -> (Ws, Ws, String) {
    let (mut a, np) = inviter(s).await;
    let mut b = open(s, &np).await.unwrap();
    assert!(matches!(
        frame(&mut a).await,
        Some(PairRelayFrame::PeerJoined(_))
    ));
    assert!(matches!(
        frame(&mut b).await,
        Some(PairRelayFrame::PeerJoined(_))
    ));
    (a, b, np)
}

#[tokio::test]
async fn a_code_pairs_two_sides_and_forwards_their_frames_in_order_both_ways() {
    let s = start(busy()).await;
    let (mut a, mut b, _) = paired(&s).await;
    for i in 0..5u8 {
        send(&mut a, vec![i; 1000 + usize::from(i)]).await;
        match frame(&mut b).await {
            Some(PairRelayFrame::Peer(bytes)) => assert_eq!(bytes, vec![i; 1000 + usize::from(i)]),
            other => panic!("{other:?}"),
        }
    }
    send(&mut b, vec![9; 65535]).await;
    assert_eq!(
        frame(&mut a).await,
        Some(PairRelayFrame::Peer(vec![9; 65535]))
    );
}

#[tokio::test]
async fn a_third_participant_gets_nameplate_used_and_a_finished_session_burns_the_nameplate() {
    let s = start(busy()).await;
    let (mut a, mut b, np) = paired(&s).await;
    let mut third = open(&s, &np).await.unwrap();
    assert_eq!(closed_with(&mut third).await, Error::NameplateUsed);
    drop(a.close(None).await);
    send(&mut b, vec![1]).await;
    assert_eq!(closed_with(&mut b).await, Error::PeerGone);
    let mut late = open(&s, &np).await.unwrap();
    assert_eq!(
        closed_with(&mut late).await,
        Error::NameplateUsed,
        "burned until it expires"
    );
    // The burned nameplate is not handed out again while it lives, and is after it expired.
    assert_eq!(s.state.pairs.len(), 1);
    s.time.fetch_add(601, Ordering::Relaxed);
    s.state.sweep();
    assert!(s.state.pairs.is_empty());
}

#[tokio::test]
async fn frames_sent_before_the_peer_left_are_delivered_first() {
    let s = start(busy()).await;
    let (mut a, mut b, _) = paired(&s).await;
    send(&mut a, vec![1; 10]).await;
    send(&mut a, vec![2; 10]).await;
    drop(a);
    assert_eq!(frame(&mut b).await, Some(PairRelayFrame::Peer(vec![1; 10])));
    assert_eq!(frame(&mut b).await, Some(PairRelayFrame::Peer(vec![2; 10])));
    assert_eq!(closed_with(&mut b).await, Error::PeerGone);
}

#[tokio::test]
async fn a_channel_that_never_had_two_does_not_burn_its_nameplate() {
    let s = start(busy()).await;
    let (a, np) = inviter(&s).await;
    drop(a);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(s.state.pairs.is_empty());
    let err = open(&s, &np).await.unwrap_err();
    assert!(err.to_string().contains("404"), "{err}");
}

#[tokio::test]
async fn an_invite_nameplate_is_made_by_its_first_participant() {
    let s = start(busy()).await;
    let np = "AAAAAAAAAAAAAAAAAAAAAA";
    let mut a = open(&s, np).await.unwrap();
    let mut b = open(&s, np).await.unwrap();
    assert!(matches!(
        frame(&mut a).await,
        Some(PairRelayFrame::PeerJoined(_))
    ));
    assert!(matches!(
        frame(&mut b).await,
        Some(PairRelayFrame::PeerJoined(_))
    ));
    send(&mut a, vec![3]).await;
    assert_eq!(frame(&mut b).await, Some(PairRelayFrame::Peer(vec![3])));
    let mut c = open(&s, np).await.unwrap();
    assert_eq!(closed_with(&mut c).await, Error::NameplateUsed);
    // Neither malformed nameplates nor unknown codes upgrade.
    for bad in ["12", "1234", "abc", "short", "AAAAAAAAAAAAAAAAAAAAA!"] {
        assert!(open(&s, bad).await.is_err(), "{bad}");
    }
    assert!(open(&s, "999").await.is_err());
}

#[tokio::test]
async fn a_channel_closes_after_its_life_and_the_clock_restarts_when_the_second_joins() {
    let mut c = busy();
    c.timing.pair_secs = 2;
    let s = start(c).await;
    let (mut alone, _) = inviter(&s).await;
    let started = std::time::Instant::now();
    assert_eq!(closed_with(&mut alone).await, Error::Expired);
    assert!(started.elapsed() >= Duration::from_millis(1800));
    let (mut a, np) = inviter(&s).await;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let mut b = open(&s, &np).await.unwrap();
    let joined = std::time::Instant::now();
    assert!(matches!(
        frame(&mut a).await,
        Some(PairRelayFrame::PeerJoined(_))
    ));
    assert_eq!(closed_with(&mut a).await, Error::Expired);
    assert!(
        joined.elapsed() >= Duration::from_millis(1800),
        "10 minutes after the second joined"
    );
    assert!(matches!(
        frame(&mut b).await,
        Some(PairRelayFrame::PeerJoined(_))
    ));
    assert_eq!(closed_with(&mut b).await, Error::Expired);
}

#[tokio::test]
async fn a_message_over_65535_bytes_or_an_empty_or_text_one_ends_the_connection() {
    let s = start(busy()).await;
    let (mut a, mut b, _) = paired(&s).await;
    send(&mut a, vec![0; 65536]).await;
    while frame(&mut a).await.is_some() {}
    assert_eq!(closed_with(&mut b).await, Error::PeerGone);
    let (mut a, mut b, _) = paired(&s).await;
    send(&mut a, vec![]).await;
    assert_eq!(closed_with(&mut a).await, Error::BadRequest);
    assert_eq!(closed_with(&mut b).await, Error::PeerGone);
    let (mut a, _b, _) = paired(&s).await;
    a.send(Message::Text("hi".into())).await.unwrap();
    assert_eq!(closed_with(&mut a).await, Error::BadRequest);
}

#[tokio::test]
async fn allocations_are_limited_per_ip_and_in_total() {
    let mut c = busy();
    c.limits.pair_per_ip_hour = 3;
    let s = start(c).await;
    let mut held = Vec::new();
    for _ in 0..3 {
        held.push(inviter(&s).await);
    }
    let err = open(&s, "code").await.unwrap_err();
    assert!(err.to_string().contains("429"), "{err}");
    let mut c = busy();
    c.limits.max_pairs = 2;
    let s = start(c).await;
    let _a = inviter(&s).await;
    let _b = inviter(&s).await;
    let err = open(&s, "code").await.unwrap_err();
    assert!(err.to_string().contains("429"), "{err}");
    // Invites have their own cap: full codes do not stop them, nor full invites codes.
    let _c = open(&s, "AAAAAAAAAAAAAAAAAAAAAA").await.unwrap();
    let _d = open(&s, "BAAAAAAAAAAAAAAAAAAAAA").await.unwrap();
    let err = open(&s, "CAAAAAAAAAAAAAAAAAAAAA").await.unwrap_err();
    assert!(err.to_string().contains("429"), "{err}");
}

fn pair_watch_body(tag: u8) -> Vec<u8> {
    let mut w = WatchRequest {
        expires: common::START + 3600,
        token: Some(push::wake_token(tag)),
        ..WatchRequest::default()
    };
    w.notice = Some(vec![9; 20]);
    w.encode()
}

async fn post_watch(s: &Server, np: &str, token: u8, tag: u8) -> client::Resp {
    let path = format!("/v1/pair/{np}/watch");
    post(s, &path, token, tag).await
}
async fn post(s: &Server, path: &str, token: u8, tag: u8) -> client::Resp {
    let headers = [client::token_header(token)];
    let body = Source::Bytes(pair_watch_body(tag));
    client::send(s.addr, "POST", path, &headers, body).await
}

async fn with_push() -> (Server, push::FakePush) {
    let fake = push::fake_push(PushOutcome::Sent).await;
    let url = fake.url.clone();
    let mut c = busy();
    c.push_url = Some(url);
    (start(c).await, fake)
}
async fn settle() {
    tokio::time::sleep(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn a_pair_watch_fires_when_the_joiner_arrives_first() {
    let (s, fake) = with_push().await;
    let np = hf_proto::pairing::base64url(&[1; 16]);
    let res = post_watch(&s, &np, 1, 5).await;
    assert_eq!(res.status, 202);
    let created = WatchCreated::decode(&res.body().await).unwrap();
    assert_eq!(created.expires, common::START + 3600);
    assert_eq!(fake.count(), 0, "the inviter is not connected");
    let _joiner = open(&s, &np).await.unwrap();
    settle().await;
    let seen = fake.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].token, push::wake_token(5));
    assert_eq!(seen[0].notice, Some(vec![9; 20]));
    assert_eq!(seen[0].mailbox, None, "a pair watch names no mailbox");
    assert_eq!(s.state.watches.len(), 1, "the watch stays after firing");
}

#[tokio::test]
async fn the_inviters_own_connection_does_not_fire_its_watch() {
    let (s, fake) = with_push().await;
    let np = hf_proto::pairing::base64url(&[6; 16]);
    assert_eq!(post_watch(&s, &np, 1, 5).await.status, 202);
    let inviter = open_with(&s, &np, 1).await;
    settle().await;
    assert_eq!(fake.count(), 0, "the token holder is the inviter");
    drop(inviter);
    settle().await;
    let _joiner = open(&s, &np).await.unwrap();
    settle().await;
    assert_eq!(fake.count(), 1, "a guest still wakes it");
}
#[tokio::test]
async fn a_second_pair_watch_is_409() {
    let (s, fake) = with_push().await;
    let np = hf_proto::pairing::base64url(&[2; 16]);
    assert_eq!(post_watch(&s, &np, 1, 5).await.status, 202);
    let res = post_watch(&s, &np, 2, 6).await;
    assert_eq!(res.status, 409);
    let kind = RelayError::decode(&res.body().await).unwrap().code;
    assert_eq!(kind, Error::NameplateUsed);
    assert_eq!(s.state.watches.len(), 1, "the first one wins");
    assert_eq!(post_watch(&s, &np, 1, 6).await.status, 202, "replaced");
    let _joiner = open(&s, &np).await.unwrap();
    settle().await;
    assert_eq!(fake.count(), 1);
    assert_eq!(fake.seen.lock().unwrap()[0].token, push::wake_token(6));
    let code = post(&s, "/v1/pair/123/watch", 1, 5).await;
    assert_eq!(code.status, 404);
}
#[tokio::test]
async fn the_watch_survives_a_lone_participant_leaving() {
    let (s, fake) = with_push().await;
    let np = hf_proto::pairing::base64url(&[4; 16]);
    assert_eq!(post_watch(&s, &np, 1, 5).await.status, 202);
    for _ in 0..5 {
        drop(open(&s, &np).await.unwrap());
        settle().await;
    }
    assert_eq!(fake.count(), 3, "three fires at most in its life");
    assert_eq!(s.state.watches.len(), 1, "it stays until a second one");
}
#[tokio::test]
async fn the_watch_is_deleted_when_both_are_connected() {
    let (s, fake) = with_push().await;
    let np = hf_proto::pairing::base64url(&[5; 16]);
    assert_eq!(post_watch(&s, &np, 1, 5).await.status, 202);
    let _a = open(&s, &np).await.unwrap();
    settle().await;
    assert_eq!(fake.count(), 1);
    let _b = open(&s, &np).await.unwrap();
    settle().await;
    assert!(s.state.watches.is_empty(), "gone with the second one");
    assert_eq!(fake.count(), 1, "not fired again");
}
#[tokio::test]
async fn pair_watches_obey_the_per_ip_limit() {
    let (s, _fake) = with_push().await;
    for i in 0..640u16 {
        s.time.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut seed = [0; 16];
        seed[..2].copy_from_slice(&i.to_be_bytes());
        let np = hf_proto::pairing::base64url(&seed);
        assert_eq!(post_watch(&s, &np, 1, 5).await.status, 202, "{i}");
    }
    let np = hf_proto::pairing::base64url(&[255; 16]);
    let res = post_watch(&s, &np, 1, 5).await;
    assert_eq!(res.status, 429);
    assert_eq!(
        RelayError::decode(&res.body().await).unwrap().code,
        Error::RateLimited
    );
}

#[tokio::test]
async fn invite_joins_have_their_own_limit_beside_codes() {
    let mut c = busy();
    c.limits.pair_invite_per_ip_hour = 2;
    c.limits.pair_per_ip_hour = 1;
    let s = start(c).await;
    let np = hf_proto::pairing::base64url(&[7; 16]);
    let _a = open(&s, &np).await.unwrap();
    let _b = open(&s, &np).await.unwrap();
    let np2 = hf_proto::pairing::base64url(&[8; 16]);
    let err = open(&s, &np2).await.unwrap_err();
    assert!(err.to_string().contains("429"), "{err}");
    let _code = inviter(&s).await;
}
