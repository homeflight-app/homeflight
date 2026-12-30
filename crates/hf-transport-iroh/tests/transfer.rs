#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::cast_possible_truncation,
    clippy::duration_suboptimal_units,
    missing_docs
)]

mod relay_server;

use std::io::Cursor;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, LazyLock};
use std::task::{Context, Poll};
use std::time::Duration;

use hf_proto::envelope::chunk::ObjectHeader;
use hf_transport_iroh::{Allow, Config, Error, IrohTransport, PathKind};
use iroh::tls::CaTlsConfig;
use iroh::{EndpointAddr, EndpointId, RelayUrl, SecretKey, TransportAddr};
use tokio::io::AsyncWrite;

const CHUNK: usize = 16 * 1024 * 1024;
const TOTAL: usize = 100 * 1024 * 1024;

fn allow_all() -> Allow {
    Allow(Arc::new(|_| true))
}

fn allow_only(id: EndpointId) -> Allow {
    Allow(Arc::new(move |p| *p == id))
}

fn config(key: SecretKey, allow: Allow) -> Config {
    let mut c = Config::new(key, allow);
    c.mdns = false;
    c.port_mapping = false;
    c
}

fn pattern() -> Vec<u8> {
    (0..CHUNK)
        .map(|i| (i.wrapping_mul(31) >> 3) as u8)
        .collect()
}

fn fnv(mut h: u64, bytes: &[u8]) -> u64 {
    for b in bytes {
        h = (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

#[derive(Default)]
struct Sink {
    hash: u64,
    len: u64,
}

impl AsyncWrite for Sink {
    fn poll_write(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        b: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        self.hash = fnv(self.hash, b);
        self.len += b.len() as u64;
        Poll::Ready(Ok(b.len()))
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

/// The two 100 MiB transfers take this lock so they never run at the same time.
static HEAVY: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(|| tokio::sync::Mutex::new(()));

/// Sends 100 MiB as chunk objects 1..=7 and checks every byte on the other side.
async fn transfer_100_mib(a: &IrohTransport, b: Arc<IrohTransport>, to: EndpointAddr) -> PathKind {
    let _alone = HEAVY.lock().await;
    let data = pattern();
    let recv = tokio::spawn(async move {
        let mut got = Vec::new();
        for _ in 0..7 {
            let obj = b.accept().await.expect("object");
            let n = obj.header.n;
            let mut sink = Sink {
                hash: 0xcbf2_9ce4_8422_2325,
                len: 0,
            };
            obj.copy_to(&mut sink).await.expect("body");
            got.push((n, sink.len, sink.hash));
        }
        got.sort_unstable();
        got
    });
    let mut last = PathKind::Relay;
    for n in 1..=7u64 {
        let len = (TOTAL - (n as usize - 1) * CHUNK).min(CHUNK);
        let header = ObjectHeader {
            transfer_id: [7; 16],
            n,
            length: len as u64,
            ..Default::default()
        };
        last = a
            .send_object(to.clone(), &header, Cursor::new(&data[..len]))
            .await
            .unwrap()
            .path;
    }
    let limit = Duration::from_secs(60) + Duration::from_secs(TOTAL as u64 / (1024 * 1024));
    let got = tokio::time::timeout(limit, recv).await.unwrap().unwrap();
    let mut total = 0;
    for (n, len, hash) in got {
        let want = (TOTAL - (n as usize - 1) * CHUNK).min(CHUNK);
        assert_eq!(len as usize, want);
        assert_eq!(hash, fnv(0xcbf2_9ce4_8422_2325, &data[..want]));
        total += len;
    }
    assert_eq!(total as usize, TOTAL);
    last
}

#[tokio::test(flavor = "multi_thread")]
async fn hundred_mib_over_loopback_goes_direct() {
    let (ka, kb) = (SecretKey::generate(), SecretKey::generate());
    let a = IrohTransport::bind(config(ka.clone(), allow_only(kb.public())))
        .await
        .unwrap();
    let b = Arc::new(
        IrohTransport::bind(config(kb.clone(), allow_only(ka.public())))
            .await
            .unwrap(),
    );
    let port = b.addr().ip_addrs().next().expect("bound address").port();
    let to = EndpointAddr::from_parts(
        kb.public(),
        [TransportAddr::Ip(SocketAddr::new(
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            port,
        ))],
    );
    assert_eq!(transfer_100_mib(&a, b.clone(), to).await, PathKind::Direct);
    let s = a.path_stats();
    assert_eq!((s.direct_bytes as usize, s.relay_bytes), (TOTAL, 0));
    let r = b.path_stats();
    assert_eq!((r.direct_objects, r.relay_objects), (7, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn relay_only_reports_relay() {
    let (url, der, _server) = relay_server::run().await;
    let relay_cfg = |key: SecretKey, allow: Allow| {
        let mut c = config(key, allow);
        c.direct = false;
        c.relays = vec![url.clone()];
        c.relay_ca = Some(CaTlsConfig::custom_roots([der.clone()]));
        c
    };
    let (ka, kb) = (SecretKey::generate(), SecretKey::generate());
    let a = IrohTransport::bind(relay_cfg(ka.clone(), allow_all()))
        .await
        .unwrap();
    let b = Arc::new(
        IrohTransport::bind(relay_cfg(kb.clone(), allow_all()))
            .await
            .unwrap(),
    );
    let to = EndpointAddr::from_parts(kb.public(), [TransportAddr::Relay(url.clone())]);
    assert_eq!(transfer_100_mib(&a, b.clone(), to).await, PathKind::Relay);
    assert_eq!(a.path_stats().direct_objects, 0);
    assert_eq!(b.path_stats().relay_bytes as usize, TOTAL);
}

#[tokio::test(flavor = "multi_thread")]
async fn unknown_node_id_is_refused_before_any_object() {
    let (ka, kb) = (SecretKey::generate(), SecretKey::generate());
    let a = IrohTransport::bind(config(ka.clone(), allow_all()))
        .await
        .unwrap();
    let b = IrohTransport::bind(config(
        kb.clone(),
        allow_only(SecretKey::generate().public()),
    ))
    .await
    .unwrap();
    let port = b.addr().ip_addrs().next().unwrap().port();
    let to = EndpointAddr::from_parts(
        kb.public(),
        [TransportAddr::Ip(SocketAddr::new(
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            port,
        ))],
    );
    let header = ObjectHeader {
        transfer_id: [1; 16],
        n: 0,
        length: 5,
        ..Default::default()
    };
    let sent = a.send_object(to, &header, Cursor::new(b"hello")).await;
    let got = tokio::time::timeout(Duration::from_millis(500), b.accept()).await;
    assert!(got.is_err(), "nothing must reach accept(): {sent:?}");
    assert!(
        matches!(sent, Err(Error::Connect(_) | Error::Stream(_))),
        "{sent:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn fifty_direct_objects_in_a_row_all_report_direct() {
    let (ka, kb) = (SecretKey::generate(), SecretKey::generate());
    let a = IrohTransport::bind(config(ka.clone(), allow_only(kb.public())))
        .await
        .unwrap();
    let b = Arc::new(
        IrohTransport::bind(config(kb.clone(), allow_only(ka.public())))
            .await
            .unwrap(),
    );
    let port = b.addr().ip_addrs().next().expect("bound address").port();
    let to = EndpointAddr::from_parts(
        kb.public(),
        [TransportAddr::Ip(SocketAddr::new(
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            port,
        ))],
    );
    for n in 0..50u64 {
        let header = ObjectHeader {
            transfer_id: [7; 16],
            n,
            length: 1,
            ..Default::default()
        };
        let sent = a
            .send_object(to.clone(), &header, Cursor::new(b"x"))
            .await
            .unwrap();
        assert_eq!(sent.path, PathKind::Direct, "object {n} sent");
        let got = tokio::time::timeout(Duration::from_secs(5), b.accept())
            .await
            .unwrap()
            .expect("object");
        let (_, path) = got.copy_telling(&mut Vec::new()).await.unwrap();
        assert_eq!(path, PathKind::Direct, "object {n} received");
    }
}

#[tokio::test]
async fn only_our_relays_are_ever_configured() {
    let ours: RelayUrl = "https://relay.example.invalid".parse().unwrap();
    let mut c = config(SecretKey::generate(), allow_all());
    c.relays = vec![ours.clone()];
    let t = IrohTransport::bind(c).await.unwrap();
    assert_eq!(t.relay_urls(), [ours]);
    let bare = IrohTransport::bind(config(SecretKey::generate(), allow_all()))
        .await
        .unwrap();
    assert!(bare.relay_urls().is_empty());
    for n0 in [
        "https://euw1-1.relay.n0.iroh.iroh.link",
        "https://use1-1.relay.n0.computer",
    ] {
        let mut c = config(SecretKey::generate(), allow_all());
        c.relays = vec![n0.parse().unwrap()];
        assert!(matches!(
            IrohTransport::bind(c).await,
            Err(Error::PublicRelay)
        ));
    }
}
