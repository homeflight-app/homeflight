//! A relay that sends garbage: the client returns an error and never panics.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use futures_util::{SinkExt, StreamExt};
use hf_transport_relay::{ClientError, RelayClient};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};

/// A WebSocket server that sends `frames` as binary messages and then closes.
async fn fake(frames: Vec<Vec<u8>>) -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((s, _)) = listener.accept().await else {
                return;
            };
            let frames = frames.clone();
            tokio::spawn(async move {
                let cb = |_: &Request, mut r: Response| {
                    r.headers_mut()
                        .insert("Sec-WebSocket-Protocol", "homeflight.v1".parse().unwrap());
                    Ok(r)
                };
                let Ok(mut ws) = tokio_tungstenite::accept_hdr_async(s, cb).await else {
                    return;
                };
                for f in frames {
                    _ = ws.send(Message::Binary(f.into())).await;
                }
                _ = ws.next().await;
            });
        }
    });
    addr
}

async fn connect(frames: Vec<Vec<u8>>) -> Result<(), ClientError> {
    let addr = fake(frames).await;
    RelayClient::connect(common::config(addr), common::keys(1))
        .await
        .map(|_| ())
}

#[tokio::test]
async fn garbage_instead_of_a_challenge_is_a_protocol_error() {
    for first in [
        vec![],
        vec![0xff; 50],
        vec![0x82, 0x01, 0xa0],
        vec![0x9f; 100],
    ] {
        assert_eq!(
            connect(vec![first]).await.unwrap_err(),
            ClientError::Protocol
        );
    }
}

#[tokio::test]
async fn a_frame_of_the_wrong_kind_instead_of_a_challenge_is_a_protocol_error() {
    let status =
        hf_proto::relay::LiveToClient::QuotaStatus(hf_proto::relay::QuotaStatus::default());
    assert_eq!(
        connect(vec![status.encode()]).await.unwrap_err(),
        ClientError::Protocol
    );
}

#[tokio::test]
async fn an_unreachable_relay_is_a_transport_error() {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    drop(l);
    let r = RelayClient::connect(common::config(addr), common::keys(1)).await;
    assert_eq!(r.err(), Some(ClientError::Transport));
}
