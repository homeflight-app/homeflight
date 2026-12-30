//! Who loses their place when no more connections fit.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::time::Duration;

use common::{Device, Server, config, start};
use futures_util::StreamExt;
use hf_crypto::keys::MailboxKey;
use hf_proto::relay::{LiveToClient, Registration};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Error as WsError;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

const PLACES: usize = 8;

async fn full(per_address: usize) -> Server {
    let mut c = config();
    c.limits.max_connections = PLACES;
    c.limits.connections_per_ip = per_address;
    start(c).await
}

/// A device that never says `hello`.
async fn silent(s: &Server) -> Device {
    Device::connect(s, MailboxKey::generate().unwrap()).await
}

/// A device that says it, up to its welcome.
async fn proven(s: &Server) -> Device {
    let mut d = silent(s).await;
    let work = Registration::Pow(d.solve(&s.state.config));
    let hello = d.hello(Some(work));
    d.send_hello(hello).await;
    let welcome = timeout(Duration::from_secs(5), d.recv()).await.unwrap();
    assert!(matches!(welcome, Some(LiveToClient::Welcome(_))));
    d
}

/// Whether its connection has ended, half a second from now at most.
async fn gone(d: &mut Device) -> bool {
    timeout(Duration::from_millis(500), d.socket.next())
        .await
        .is_ok()
}

async fn pairing(
    s: &Server,
    name: char,
) -> Result<WebSocketStream<MaybeTlsStream<TcpStream>>, WsError> {
    let url = format!("ws://{}/v1/pair/{name}{}", s.addr, "A".repeat(21));
    tokio_tungstenite::connect_async(url)
        .await
        .map(|(ws, _)| ws)
}

#[tokio::test]
async fn silent_connections_give_their_places_to_devices_the_oldest_first() {
    let s = full(100).await;
    let mut waiting = Vec::new();
    for _ in 0..PLACES {
        waiting.push(silent(&s).await);
    }
    let mut first = proven(&s).await;
    assert!(gone(&mut waiting[0]).await, "the oldest");
    assert!(!gone(&mut waiting[1]).await, "only the oldest");
    let mut devices = Vec::new();
    for _ in 1..PLACES {
        devices.push(proven(&s).await);
    }
    for d in &mut waiting[1..] {
        assert!(gone(d).await);
    }
    // All of them are of devices now: nobody else gets one, and nobody loses one.
    assert!(pairing(&s, 'B').await.is_err());
    assert!(!gone(&mut first).await);
    for d in &mut devices {
        assert!(!gone(d).await);
    }
    assert_eq!(s.state.connections.available_permits(), 0);
    drop(first);
    drop(devices);
    timeout(Duration::from_secs(5), async {
        while s.state.connections.available_permits() < PLACES {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("every place is free again, once");
}

#[tokio::test]
async fn pairing_loses_its_place_only_after_the_silent_and_never_to_an_address_over_its_limit() {
    // An IPv4 address holds four times two: as many as there are places.
    let s = full(2).await;
    let mut pair = pairing(&s, 'C').await.unwrap();
    let mut waiting = Vec::new();
    for _ in 1..PLACES {
        waiting.push(silent(&s).await);
    }
    assert!(pairing(&s, 'D').await.is_err(), "over its own limit");
    assert!(!gone(&mut waiting[0]).await);
    let quiet = Duration::from_millis(200);
    assert!(timeout(quiet, pair.next()).await.is_err(), "still there");

    let s = full(100).await;
    let mut other = pairing(&s, 'C').await.unwrap();
    let mut waiting = [silent(&s).await];
    let mut devices = Vec::new();
    for _ in 1..PLACES {
        devices.push(proven(&s).await);
    }
    assert!(gone(&mut waiting[0]).await, "newer, but it goes before");
    assert!(timeout(quiet, other.next()).await.is_err(), "still there");
    devices.push(proven(&s).await);
    assert!(timeout(quiet, other.next()).await.is_ok(), "the last to go");
}
