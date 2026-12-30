//! A peer address must never make us dial a relay that is not ours (§6.1): the endpoint strips every relay
//! URL the address names unless it is in `Config::relays`.

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod relay_server;

use std::io::Cursor;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use hf_proto::envelope::chunk::ObjectHeader;
use hf_transport_iroh::{Allow, Config, IrohTransport, PathKind};
use iroh::tls::CaTlsConfig;
use iroh::{EndpointAddr, EndpointId, RelayUrl, SecretKey, TransportAddr};
use rustls::pki_types::CertificateDer;

fn allow_only(id: EndpointId) -> Allow {
    Allow(Arc::new(move |p| *p == id))
}

fn config(key: SecretKey, allow: Allow, relay: (&RelayUrl, &CertificateDer<'static>)) -> Config {
    let mut c = Config::new(key, allow);
    c.mdns = false;
    c.port_mapping = false;
    c.relays = vec![relay.0.clone()];
    c.relay_ca = Some(CaTlsConfig::custom_roots([relay.1.clone()]));
    c
}

fn header() -> ObjectHeader {
    ObjectHeader {
        transfer_id: [3; 16],
        n: 0,
        length: 5,
        ..Default::default()
    }
}

/// A TCP listener on loopback posing as somebody else's relay. It counts the connections it receives and
/// speaks no protocol, so any connection to it is one we should not have made.
fn fake_relay() -> (RelayUrl, Arc<AtomicUsize>) {
    let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url: RelayUrl = format!("https://{}", listener.local_addr().unwrap())
        .parse()
        .unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let count = hits.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            if stream.is_ok() {
                count.fetch_add(1, Ordering::SeqCst);
            }
        }
    });
    (url, hits)
}

/// An address that names only a foreign relay is not dialed at all: the send fails and the listener is never
/// contacted.
#[tokio::test(flavor = "multi_thread")]
async fn a_foreign_relay_in_a_peer_address_is_not_dialed() {
    let (our_relay, der, _server) = relay_server::run().await;
    let (foreign, hits) = fake_relay();
    let ours = (&our_relay, &der);
    let (ka, kb) = (SecretKey::generate(), SecretKey::generate());
    let a = IrohTransport::bind(config(ka.clone(), allow_only(kb.public()), ours))
        .await
        .unwrap();
    let _b = IrohTransport::bind(config(kb.clone(), allow_only(ka.public()), ours))
        .await
        .unwrap();
    let to = EndpointAddr::from_parts(kb.public(), [TransportAddr::Relay(foreign)]);
    let sent = tokio::time::timeout(
        Duration::from_secs(5),
        a.send_object(to, &header(), Cursor::new(b"hello")),
    )
    .await;
    assert!(
        !matches!(sent, Ok(Ok(_))),
        "must not connect through a foreign relay: {sent:?}"
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        hits.load(Ordering::SeqCst),
        0,
        "the foreign relay was dialed"
    );
}

/// A foreign relay next to the peer's own address is dropped and the object still goes over the direct path.
#[tokio::test(flavor = "multi_thread")]
async fn a_foreign_relay_does_not_block_the_direct_path() {
    let (our_relay, der, _server) = relay_server::run().await;
    let (foreign, hits) = fake_relay();
    let ours = (&our_relay, &der);
    let (ka, kb) = (SecretKey::generate(), SecretKey::generate());
    let a = IrohTransport::bind(config(ka.clone(), allow_only(kb.public()), ours))
        .await
        .unwrap();
    let b = Arc::new(
        IrohTransport::bind(config(kb.clone(), allow_only(ka.public()), ours))
            .await
            .unwrap(),
    );
    let port = b.addr().ip_addrs().next().expect("bound address").port();
    let to = EndpointAddr::from_parts(
        kb.public(),
        [
            TransportAddr::Relay(foreign),
            TransportAddr::Ip(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port)),
        ],
    );
    let sent = a
        .send_object(to, &header(), Cursor::new(b"hello"))
        .await
        .unwrap();
    assert_eq!(sent.path, PathKind::Direct);
    let got = tokio::time::timeout(Duration::from_secs(5), b.accept())
        .await
        .unwrap()
        .expect("object");
    assert_eq!((got.header.length, got.peer), (5, a.id()));
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        hits.load(Ordering::SeqCst),
        0,
        "the foreign relay was dialed"
    );
}
