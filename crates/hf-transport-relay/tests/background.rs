//! A client started without its first connection (`connect_background`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use common::{config, keys, mailbox_id, rig, wait_for};
use hf_transport_relay::{ConnectionState, Event, RelayClient, token_hash};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use tokio::time::timeout;

const TOKEN: [u8; 16] = [9; 16];

/// Forwards to `target`, holding what the relay says after a hello passed until `release`.
async fn holding(target: SocketAddr, hello: Arc<Notify>, release: Arc<Notify>) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((from, _)) = listener.accept().await {
            let to = TcpStream::connect(target).await.unwrap();
            let (hello, release) = (hello.clone(), release.clone());
            tokio::spawn(forward(from, to, hello, release));
        }
    });
    addr
}

async fn forward(from: TcpStream, to: TcpStream, hello: Arc<Notify>, release: Arc<Notify>) {
    let ((mut client_in, mut client_out), (mut relay_in, mut relay_out)) =
        (from.into_split(), to.into_split());
    let (held, holds) = tokio::sync::watch::channel(false);
    let up = async move {
        let mut buf = vec![0u8; 65536];
        while let Ok(n @ 1..) = client_in.read(&mut buf).await {
            // The first binary frame of a client is its hello.
            if buf[0] == 0x82 && !*held.borrow() {
                held.send_replace(true);
                hello.notify_one();
            }
            if relay_out.write_all(&buf[..n]).await.is_err() {
                break;
            }
        }
    };
    let down = async move {
        let mut buf = vec![0u8; 65536];
        let mut released = false;
        while let Ok(n @ 1..) = relay_in.read(&mut buf).await {
            if *holds.borrow() && !released {
                release.notified().await;
                released = true;
            }
            if client_out.write_all(&buf[..n]).await.is_err() {
                break;
            }
        }
    };
    tokio::join!(up, down);
}

async fn registered(client: &RelayClient) -> bool {
    let mailbox = mailbox_id(1);
    for _ in 0..20 {
        if client.presence(&mailbox, &TOKEN).await.unwrap().is_some() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

#[tokio::test]
async fn the_tokens_given_at_the_start_are_registered_once_up() {
    let r = rig(|_| {}).await;
    let tokens = [token_hash(&TOKEN)];
    let (client, _rx) = RelayClient::connect_background(config(r.addr), keys(1), &tokens).unwrap();
    let mut state = client.connection();
    let up = state.wait_for(|s| *s == ConnectionState::Up);
    timeout(Duration::from_secs(10), up).await.unwrap().unwrap();
    assert!(registered(&client).await);
}

#[tokio::test]
async fn a_token_given_during_the_handshake_is_registered() {
    let r = rig(|_| {}).await;
    let (hello, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let addr = holding(r.addr, hello.clone(), release.clone()).await;
    let (client, mut rx) = RelayClient::connect_background(config(addr), keys(1), &[]).unwrap();
    timeout(Duration::from_secs(10), hello.notified())
        .await
        .unwrap();
    client.register_tokens(&[token_hash(&TOKEN)], &[]);
    // Time for the client to read the change while its handshake is still open.
    tokio::time::sleep(Duration::from_millis(200)).await;
    release.notify_one();
    wait_for(&mut rx, |e| matches!(e, Event::Connected(_))).await;
    assert!(registered(&client).await);
}

#[tokio::test]
async fn closing_or_dropping_does_not_wait_for_a_silent_relay() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (client, _rx) = RelayClient::connect_background(config(addr), keys(1), &[]).unwrap();
    let _first = listener.accept().await.unwrap();
    timeout(Duration::from_secs(2), client.close())
        .await
        .unwrap();
    let (client, mut rx) = RelayClient::connect_background(config(addr), keys(1), &[]).unwrap();
    let _second = listener.accept().await.unwrap();
    drop(client);
    let ended = timeout(Duration::from_secs(2), rx.recv()).await;
    assert_eq!(ended.unwrap(), None);
}
