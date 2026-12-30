//! Joins to codes that do not exist have a limit of their own.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::net::SocketAddr;
use std::time::Duration;

use futures_util::StreamExt;
use hf_proto::pairing::PairRelayFrame;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

async fn open(addr: SocketAddr, path: &str) -> Result<Ws, String> {
    let url = format!("ws://{addr}/v1/pair/{path}");
    tokio_tungstenite::connect_async(url)
        .await
        .map(|(ws, _)| ws)
        .map_err(|e| e.to_string())
}

async fn allocate(addr: SocketAddr) -> (Ws, String) {
    let mut ws = open(addr, "code").await.unwrap();
    let next = tokio::time::timeout(Duration::from_secs(5), ws.next())
        .await
        .unwrap();
    match next {
        Some(Ok(Message::Binary(b))) => match PairRelayFrame::decode(&b).unwrap() {
            PairRelayFrame::Allocated { nameplate, .. } => (ws, nameplate),
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn failed_code_joins_have_their_own_limit_and_do_not_block_allocations() {
    let mut c = common::config();
    c.limits.pair_per_ip_hour = 2;
    c.limits.connections_per_ip = 1000;
    c.limits.ip_per_second = 10_000;
    let r = common::start(c).await;
    for guess in ["000", "001"] {
        let err = open(r.addr, guess).await.unwrap_err();
        assert!(err.contains("404"), "{err}");
    }
    let exhausted = open(r.addr, "002").await.unwrap_err();
    assert!(exhausted.contains("429"), "{exhausted}");
    let (_inviter, code) = allocate(r.addr).await;
    let _joiner = open(r.addr, &code).await.unwrap();
    // The allocation and the real join spent the 2 an hour; a second allocation is refused.
    let over = open(r.addr, "code").await.unwrap_err();
    assert!(over.contains("429"), "{over}");
}
