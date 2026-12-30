//! A hostile relay: a redirect, a declared length above §6.1 and a body that never ends.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use common::{START, T, keys};
use futures_util::{SinkExt, StreamExt};
use hf_proto::common::{Ext, Signed};
use hf_proto::limits::{CHUNK_OBJECT_MAX, HEAD_MAX};
use hf_proto::push::{PushKey, PushKeys};
use hf_proto::relay::{
    Capabilities, Limits, LiveChallenge, LiveToClient, LiveWelcome, PowParams, QuotaStatus,
};
use hf_transport_relay::{ClientError, Event, RelayClient};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;

/// What the fake relay answers to the pipe `GET`.
#[derive(Clone, Copy)]
enum Answer {
    /// `302` to `http://{addr}/stolen`.
    Redirect(SocketAddr),
    /// `200` that declares `length` bytes and never sends them.
    Declared(u64),
    /// `200` streamed without a length, `length` bytes in all.
    Streamed(u64),
    /// A frame of a type of a later version before the challenge, another one after the welcome, then one
    /// of the reserved type 10 and an `error` frame.
    UnknownFrames,
    /// After the welcome: an unknown frame that is not well formed.
    MalformedFrame,
}

async fn fake(answer: Answer) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((s, _)) = listener.accept().await {
            tokio::spawn(serve(s, answer));
        }
    });
    addr
}

async fn serve(mut s: TcpStream, answer: Answer) {
    let Some(head) = head(&mut s).await else {
        return;
    };
    if !head.starts_with("GET ") {
        return;
    }
    if head.starts_with("GET /v1/capabilities ") {
        capabilities(s).await;
    } else if head.to_ascii_lowercase().contains("upgrade: websocket") {
        live(s, &head, answer).await;
    } else {
        http(s, answer).await;
    }
}

/// The `GET /v1/capabilities` answer: a proof of work with no required bits.
async fn capabilities(mut s: TcpStream) {
    let keys = Signed::new(
        PushKeys {
            keys: vec![PushKey {
                key_id: 1,
                recipient: "age1abc".into(),
                not_after: START + 3600,
                ext: Ext::default(),
            }],
            issued: START,
            ext: Ext::default(),
        },
        [0; 64],
    );
    let body = Capabilities {
        versions: vec![1],
        mailbox: false,
        pow: PowParams {
            memory_kib: 8,
            iterations: 1,
            bits: 0,
            ext: Ext::default(),
        },
        push_keys: keys,
        limits: Limits {
            pipe_wait: 5,
            free_quota: 1,
            mailbox_transfer_max: None,
            ext: Ext::default(),
        },
        iroh_relay: None,
        ext: Ext::default(),
    }
    .encode();
    let reply = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len());
    _ = s.write_all(reply.as_bytes()).await;
    _ = s.write_all(&body).await;
}

/// The request head, up to its empty line.
async fn head(s: &mut TcpStream) -> Option<String> {
    let mut out = Vec::new();
    while !out.ends_with(b"\r\n\r\n") {
        let mut b = [0u8; 1];
        if s.read(&mut b).await.ok()? == 0 || out.len() > 8192 {
            return None;
        }
        out.push(b[0]);
    }
    String::from_utf8(out).ok()
}

fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.eq_ignore_ascii_case(name).then(|| v.trim())
    })
}

/// The live connection: the upgrade, the challenge, the welcome, then what `answer` says.
async fn live(mut s: TcpStream, head: &str, answer: Answer) {
    let Some(key) = header(head, "sec-websocket-key") else {
        return;
    };
    let accept = derive_accept_key(key.as_bytes());
    let reply = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Accept: {accept}\r\nSec-WebSocket-Protocol: homeflight.v1\r\n\r\n"
    );
    if s.write_all(reply.as_bytes()).await.is_err() {
        return;
    }
    let mut ws = WebSocketStream::from_raw_socket(s, Role::Server, None).await;
    if matches!(answer, Answer::UnknownFrames) {
        let frame = vec![0x82, 0x18, 0x40, 0xa0]; // `[64, {}]`
        _ = ws.send(Message::Binary(frame.into())).await;
    }
    let challenge = LiveToClient::Challenge(LiveChallenge {
        nonce: [3; 32],
        time: START,
        registration: vec![7; 16],
        ext: Ext::default(),
    });
    if ws
        .send(Message::Binary(challenge.encode().into()))
        .await
        .is_err()
    {
        return;
    }
    while let Some(Ok(frame)) = ws.next().await {
        if matches!(frame, Message::Binary(_)) {
            let welcome = LiveToClient::Welcome(Box::new(LiveWelcome {
                quota: QuotaStatus::default(),
                ext: Ext::default(),
            }));
            _ = ws.send(Message::Binary(welcome.encode().into())).await;
            break;
        }
    }
    // `[13, {}]`, `[10, {}]`, then `[12, {1: 7}]`: rate-limited. The other lacks its second item.
    let error = &[0x82, 0x0c, 0xa1, 0x01, 0x07][..];
    let frames: &[&[u8]] = match answer {
        Answer::UnknownFrames => &[&[0x82, 0x0d, 0xa0], &[0x82, 0x0a, 0xa0], error],
        Answer::MalformedFrame => &[&[0x82, 0x0d], error],
        _ => &[],
    };
    for frame in frames {
        _ = ws.send(Message::Binary(frame.to_vec().into())).await;
    }
    while ws.next().await.is_some() {}
}

async fn http(mut s: TcpStream, answer: Answer) {
    match answer {
        Answer::Redirect(to) => {
            let reply = format!(
                "HTTP/1.1 302 Found\r\nLocation: http://{to}/stolen\r\nContent-Length: 0\r\n\r\n"
            );
            _ = s.write_all(reply.as_bytes()).await;
        }
        Answer::Declared(length) => {
            let reply = format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n");
            _ = s.write_all(reply.as_bytes()).await;
            let mut b = [0u8; 1];
            _ = s.read(&mut b).await;
        }
        Answer::Streamed(length) => streamed(&mut s, length).await,
        Answer::UnknownFrames | Answer::MalformedFrame => {}
    }
}

/// Bytes of a chunked piece.
const PIECE: u64 = 64 * 1024;

async fn streamed(s: &mut TcpStream, length: u64) {
    if s.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n")
        .await
        .is_err()
    {
        return;
    }
    let piece = vec![0xa5u8; usize::try_from(PIECE).unwrap_or(1)];
    let mut left = length;
    while left > 0 {
        let take = usize::try_from(left.min(PIECE)).unwrap_or(0);
        let size = format!("{take:x}\r\n");
        let sent = async {
            s.write_all(size.as_bytes()).await?;
            s.write_all(&piece[..take]).await?;
            s.write_all(b"\r\n").await
        };
        if sent.await.is_err() {
            return;
        }
        left -= take as u64;
    }
    _ = s.write_all(b"0\r\n\r\n").await;
}

/// A listener that only says whether it was ever contacted.
async fn trap(reached: Arc<AtomicBool>) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while listener.accept().await.is_ok() {
            reached.store(true, Ordering::Relaxed);
        }
    });
    addr
}

/// A client of the fake relay whose live events nobody reads.
async fn client(addr: SocketAddr) -> RelayClient {
    let (c, rx) = RelayClient::connect(common::config(addr), keys(1))
        .await
        .unwrap();
    std::mem::forget(rx);
    c
}

#[tokio::test]
async fn a_redirect_is_refused_and_its_target_hears_nothing() {
    let reached = Arc::new(AtomicBool::new(false));
    let addr = fake(Answer::Redirect(trap(reached.clone()).await)).await;
    let mut out = Vec::new();
    let err = client(addr)
        .await
        .recv_object(&T, 1, None, &mut out)
        .await
        .unwrap_err();
    assert!(out.is_empty());
    assert_eq!(err, ClientError::Status(302));
    assert!(
        !reached.load(Ordering::Relaxed),
        "the redirect target was asked for the object"
    );
}

#[tokio::test]
async fn a_declared_length_above_the_maximum_fails_before_writing() {
    let addr = fake(Answer::Declared(CHUNK_OBJECT_MAX + 1)).await;
    let mut out = Vec::new();
    let err = tokio::time::timeout(
        Duration::from_secs(5),
        client(addr).await.recv_object(&T, 1, None, &mut out),
    )
    .await
    .expect("the length is refused instead of waiting for the body")
    .unwrap_err();
    assert_eq!(err, ClientError::Protocol);
    assert!(out.is_empty());
}

#[tokio::test]
async fn a_streamed_body_stops_at_the_maximum() {
    // Object 0 is a head: its maximum is 4 MiB, not 16.
    let addr = fake(Answer::Streamed(HEAD_MAX + 64 * 1024)).await;
    let mut out = Vec::new();
    let err = client(addr)
        .await
        .recv_object(&T, 0, None, &mut out)
        .await
        .unwrap_err();
    assert_eq!(err, ClientError::Protocol);
    assert!(
        u64::try_from(out.len()).unwrap_or(u64::MAX) <= HEAD_MAX,
        "wrote {} bytes",
        out.len()
    );
}

#[tokio::test]
async fn a_streamed_body_without_a_declared_length_is_taken() {
    let addr = fake(Answer::Streamed(1000)).await;
    let mut out = Vec::new();
    let got = client(addr)
        .await
        .recv_object(&T, 0, None, &mut out)
        .await
        .unwrap();
    assert_eq!(got.length, 1000);
    assert_eq!(out.len(), 1000);
}

#[tokio::test]
async fn a_malformed_frame_of_an_unknown_type_still_ends_the_connection() {
    let addr = fake(Answer::MalformedFrame).await;
    let (_c, mut events) = RelayClient::connect(common::config(addr), keys(1))
        .await
        .unwrap();
    assert!(matches!(events.recv().await, Some(Event::Connected(_))));
    assert_eq!(events.recv().await, Some(Event::Disconnected));
}

#[tokio::test]
async fn a_frame_of_an_unknown_type_is_ignored_and_the_connection_stays() {
    let addr = fake(Answer::UnknownFrames).await;
    let (_c, mut events) = RelayClient::connect(common::config(addr), keys(1))
        .await
        .unwrap();
    let mut next = async || {
        tokio::time::timeout(Duration::from_secs(5), events.recv())
            .await
            .unwrap()
            .unwrap()
    };
    assert!(matches!(next().await, Event::Connected(_)));
    assert_eq!(next().await, Event::Error(hf_proto::Error::RateLimited));
}
