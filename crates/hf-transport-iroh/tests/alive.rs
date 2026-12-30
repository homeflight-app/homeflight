//! `connect` over a connection kept from before: it must hear from the peer, which may be gone.

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::io::Cursor;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use hf_proto::envelope::chunk::ObjectHeader;
use hf_transport_iroh::{Allow, Config, IrohTransport};
use iroh::{EndpointAddr, SecretKey, TransportAddr};
use tokio::runtime::Runtime;

async fn bind(key: SecretKey, other: SecretKey) -> IrohTransport {
    let other = other.public();
    let mut config = Config::new(key, Allow(Arc::new(move |p| *p == other)));
    config.mdns = false;
    config.port_mapping = false;
    IrohTransport::bind(config).await.unwrap()
}

/// `a`, a peer in a runtime of its own that has taken one object from it, and the peer's address.
async fn connected(theirs: &Runtime) -> (IrohTransport, Arc<IrohTransport>, EndpointAddr) {
    let (ka, kb) = (SecretKey::generate(), SecretKey::generate());
    let a = bind(ka.clone(), kb.clone()).await;
    let b = theirs.spawn(bind(kb, ka)).await.unwrap();
    let port = b.addr().ip_addrs().next().unwrap().port();
    let local = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    let to_b = EndpointAddr::from_parts(b.id(), [TransportAddr::Ip(local)]);
    let b = Arc::new(b);
    let taking = Arc::clone(&b);
    let taken = theirs.spawn(async move {
        let object = taking.accept().await.unwrap();
        object.copy_to(&mut Vec::new()).await.unwrap();
    });
    let header = ObjectHeader {
        transfer_id: [9; 16],
        length: 1,
        ..ObjectHeader::default()
    };
    a.send_object(to_b.clone(), &header, Cursor::new(b"x"))
        .await
        .unwrap();
    taken.await.unwrap();
    (a, b, to_b)
}

#[tokio::test(flavor = "multi_thread")]
async fn connect_returns_at_once_when_the_peer_is_there() {
    let theirs = Runtime::new().unwrap();
    let (a, _b, to_b) = connected(&theirs).await;
    // Past the acknowledgements of the object: what is heard next is the answer.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let started = Instant::now();
    a.connect(&to_b).await.unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
    theirs.shutdown_background();
}

#[tokio::test(flavor = "multi_thread")]
async fn connect_does_not_return_when_the_peer_has_gone_silent() {
    let theirs = Runtime::new().unwrap();
    let (a, b, to_b) = connected(&theirs).await;
    // It stops without a word, as a phone that sleeps: nothing of it runs any more.
    theirs.shutdown_background();
    tokio::time::sleep(Duration::from_secs(1)).await;
    let connected = tokio::time::timeout(Duration::from_secs(3), a.connect(&to_b)).await;
    assert!(connected.is_err(), "{connected:?}");
    drop(b);
}
