//! While we dial a peer where it no longer is, it dials us: that connection is taken at once.

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::io::Cursor;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use hf_proto::envelope::chunk::ObjectHeader;
use hf_transport_iroh::{ALPN, Allow, Config, IrohTransport};
use iroh::endpoint::PortmapperConfig;
use iroh::endpoint::presets::Minimal;
use iroh::{Endpoint, EndpointAddr, RelayMode, SecretKey, TransportAddr};
use tokio::net::UdpSocket;
use tokio::runtime::Runtime;
use tokio::time::{Instant, sleep, timeout};

const SOON: Duration = Duration::from_secs(2);

async fn bind(key: SecretKey) -> IrohTransport {
    let mut config = Config::new(key, Allow(Arc::new(|_| true)));
    config.mdns = false;
    config.port_mapping = false;
    IrohTransport::bind(config).await.unwrap()
}

fn local(of: &IrohTransport) -> SocketAddr {
    let mut addrs = of
        .addr()
        .ip_addrs()
        .copied()
        .collect::<Vec<_>>()
        .into_iter();
    let port = addrs.find(SocketAddr::is_ipv4).unwrap().port();
    (Ipv4Addr::LOCALHOST, port).into()
}

fn at(of: &IrohTransport, addr: SocketAddr) -> EndpointAddr {
    EndpointAddr::from_parts(of.id(), [TransportAddr::Ip(addr)])
}

/// `from` sends object `n` to `to`, which it dials at `addr`, and it arrives.
async fn goes(from: &IrohTransport, to: &IrohTransport, addr: SocketAddr, n: u64) {
    let header = ObjectHeader {
        transfer_id: [7; 16],
        n,
        length: 3,
        ..ObjectHeader::default()
    };
    let sent = from.send_object(at(to, addr), &header, Cursor::new(b"abc"));
    let taken = async {
        let object = to.accept().await.unwrap();
        assert_eq!(object.header.n, n);
        object.copy_to(&mut Vec::new()).await.unwrap();
    };
    let (sent, ()) = timeout(SOON, async { tokio::join!(sent, taken) })
        .await
        .expect("too late");
    sent.unwrap();
}

/// Carries what comes to `socket` between `b` and whoever else.
async fn carry(socket: UdpSocket, b: SocketAddr) {
    let (mut buf, mut a) = (vec![0; 65536], None);
    loop {
        let (n, from) = socket.recv_from(&mut buf).await.unwrap();
        let to = if from == b { a } else { Some(b) };
        if from != b {
            a = Some(from);
        }
        if let Some(to) = to {
            let _ = socket.send_to(&buf[..n], to).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_that_dials_a_dead_address_goes_on_what_the_peer_dials() {
    let (a, b) = (
        bind(SecretKey::generate()).await,
        bind(SecretKey::generate()).await,
    );
    let dead = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let addr = dead.local_addr().unwrap();
    let dials = async {
        sleep(Duration::from_millis(300)).await;
        b.connect(&at(&a, local(&a))).await.unwrap();
    };
    tokio::join!(goes(&a, &b, addr, 1), dials);
    // The address comes alive and the dial left behind connects, or not: both ways go on.
    let carried = tokio::spawn(carry(dead, local(&b)));
    for n in 2..14 {
        goes(&a, &b, addr, n).await;
        goes(&b, &a, local(&a), n).await;
        sleep(Duration::from_millis(500)).await;
    }
    carried.abort();
    a.close().await;
    b.close().await;
}

/// The peer's own firewall drops our dial until the peer dials us; QUIC then tries again ever more seldom.
/// Here nobody is at the peer's address at first.
#[tokio::test(flavor = "multi_thread")]
async fn a_send_whose_dial_was_dropped_goes_on_what_the_peer_dials() {
    let a = bind(SecretKey::generate()).await;
    let silent = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let (addr, key) = (silent.local_addr().unwrap(), SecretKey::generate());
    let to_b = EndpointAddr::from_parts(key.public(), [TransportAddr::Ip(addr)]);
    let header = ObjectHeader {
        length: 3,
        transfer_id: [7; 16],
        ..ObjectHeader::default()
    };
    let sent = async {
        let sent = a.send_object(to_b, &header, Cursor::new(b"abc")).await;
        sent.unwrap();
        Instant::now()
    };
    let dials = async {
        // QUIC tries at 0, 1, 3, 6, 10 and 15 s.
        sleep(Duration::from_millis(10_200)).await;
        drop(silent);
        let b = Endpoint::builder(Minimal)
            .secret_key(key)
            .alpns(vec![ALPN.to_vec()])
            .relay_mode(RelayMode::Disabled)
            .portmapper_config(PortmapperConfig::Disabled)
            .clear_ip_transports()
            .bind_addr(addr)
            .unwrap();
        let b = b.bind().await.unwrap();
        let conn = b.connect(at(&a, local(&a)), ALPN).await.unwrap();
        let since = Instant::now();
        // The dial left behind connects too, and closes nothing.
        let late = async { b.accept().await.unwrap().await.unwrap() };
        let late = timeout(Duration::from_secs(9), late).await.unwrap();
        sleep(Duration::from_secs(2)).await;
        assert!(conn.close_reason().is_none() && late.close_reason().is_none());
        (since, b)
    };
    let (sent, (since, _b)) = tokio::join!(sent, dials);
    let took = sent.saturating_duration_since(since);
    assert!(took < SOON, "{took:?}");
}

/// It went without a word: what is kept from before says nothing for 30 s.
#[tokio::test(flavor = "multi_thread")]
async fn a_peer_that_starts_again_and_dials_is_connected() {
    let (a, key) = (bind(SecretKey::generate()).await, SecretKey::generate());
    let before = Runtime::new().unwrap();
    let old = before.spawn(bind(key.clone())).await.unwrap();
    let addr = local(&old);
    goes(&a, &old, addr, 1).await;
    before.shutdown_background();
    sleep(Duration::from_millis(500)).await;
    let b = bind(key).await;
    let to_b = at(&b, addr);
    let dials = async {
        sleep(Duration::from_millis(300)).await;
        b.connect(&at(&a, local(&a))).await.unwrap();
    };
    let (connected, ()) = tokio::join!(timeout(SOON, a.connect(&to_b)), dials);
    connected.expect("too late").unwrap();
    goes(&a, &b, addr, 2).await;
    drop(old);
}
