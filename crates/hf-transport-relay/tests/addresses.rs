//! A relay whose name has an IPv6 address that does not answer and an IPv4 one that does: `localhost`,
//! with a listener on `::1` that takes no more connections.
#![cfg(target_os = "linux")] // Only there does a full listener leave a caller without an answer.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use common::*;
use hf_transport_relay::{RelayClient, RelayConfig, RelaySender};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::time::timeout;

/// Less than the 15 s that a try has.
const SOON: Duration = Duration::from_secs(5);

/// A listener on `[::1]:port` whose queue is full, and what fills it.
struct Mute {
    listener: TcpListener,
    held: Vec<TcpStream>,
}

async fn mute(port: u16) -> Mute {
    let address: SocketAddr = format!("[::1]:{port}").parse().unwrap();
    let socket = TcpSocket::new_v6().unwrap();
    socket.bind(address).unwrap();
    let listener = socket.listen(1).unwrap();
    let mut held = Vec::new();
    while let Ok(taken) = timeout(Duration::from_millis(500), TcpStream::connect(address)).await {
        held.push(taken.unwrap());
        assert!(held.len() < 64, "the queue does not fill");
    }
    Mute { listener, held }
}

/// The relay of `r` by its name; `None` where `localhost` has not both addresses, IPv6 first.
async fn by_name(r: &Rig) -> Option<RelayConfig> {
    let port = r.addr.port();
    let all = tokio::net::lookup_host(("localhost", port)).await.unwrap();
    let all: Vec<_> = all.collect();
    let both = all.first().is_some_and(SocketAddr::is_ipv6) && all.contains(&r.addr);
    if !both {
        eprintln!("skipped: localhost is {all:?}");
        return None;
    }
    let mut config = config(r.addr);
    config.url = format!("http://localhost:{port}");
    Some(config)
}

#[tokio::test]
async fn the_live_connection_opens_on_the_address_that_answers() {
    let r = rig(|_| {}).await;
    let Some(config) = by_name(&r).await else {
        return;
    };
    let mute = mute(r.addr.port()).await;
    let start = Instant::now();
    let live = timeout(SOON, RelayClient::connect(config, keys(1))).await;
    let live = live.expect("no answer in time").unwrap();
    eprintln!("live after {:?}", start.elapsed());

    // The try that lost is closed: with room in the queue again it does not come back.
    for _ in 0..mute.held.len() {
        mute.listener.accept().await.unwrap();
    }
    let late = timeout(Duration::from_secs(4), mute.listener.accept()).await;
    assert!(late.is_err(), "the other try went on: {late:?}");
    drop(live);
}

#[tokio::test]
async fn the_pairing_channel_opens_on_the_address_that_answers() {
    let r = rig(|_| {}).await;
    let Some(config) = by_name(&r).await else {
        return;
    };
    let _mute = mute(r.addr.port()).await;
    let sender = RelaySender::new(config).unwrap();
    let channel = sender.pair_channel("AAAAAAAAAAAAAAAAAAAAAA", &[1; 16]);
    let channel = timeout(SOON, channel).await.expect("no answer in time");
    channel.unwrap();
}
