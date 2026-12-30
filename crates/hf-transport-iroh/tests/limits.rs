//! Object limits of §6.2 rules 3, 4 and 7, attacked by a raw peer that writes bytes by hand.

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use hf_proto::envelope::chunk::ObjectHeader;
use hf_proto::limits::{CHUNK_OBJECT_MAX, CHUNKS_PER_TRANSFER, HEAD_MAX};
use hf_transport_iroh::{ALPN, Allow, Config, Error, IrohTransport, MAX_STREAMS};
use iroh::endpoint::presets::Minimal;
use iroh::endpoint::{Connection, ConnectionError, PortmapperConfig, VarInt};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode, SecretKey, TransportAddr};

fn allow_only(id: EndpointId) -> Allow {
    Allow(Arc::new(move |p| *p == id))
}

/// A transport and a raw iroh endpoint whose node id is in the transport's allow-list.
struct Harness {
    server: IrohTransport,
    peer: Endpoint,
    addr: EndpointAddr,
}

impl Harness {
    async fn new() -> Self {
        let key = SecretKey::generate();
        let mut config = Config::new(SecretKey::generate(), allow_only(key.public()));
        config.mdns = false;
        config.port_mapping = false;
        let server = IrohTransport::bind(config).await.unwrap();
        let port = server.addr().ip_addrs().next().unwrap().port();
        let addr = EndpointAddr::from_parts(
            server.id(),
            [TransportAddr::Ip(SocketAddr::new(
                IpAddr::V4(Ipv4Addr::LOCALHOST),
                port,
            ))],
        );
        let peer = Endpoint::builder(Minimal)
            .secret_key(key)
            .alpns(vec![ALPN.to_vec()])
            .relay_mode(RelayMode::Disabled)
            .portmapper_config(PortmapperConfig::Disabled)
            .bind()
            .await
            .unwrap();
        Harness { server, peer, addr }
    }

    async fn connect(&self) -> Connection {
        self.peer.connect(self.addr.clone(), ALPN).await.unwrap()
    }

    /// Asserts that nothing reaches `accept()` shortly.
    async fn assert_nothing_accepted(&self) {
        let got = tokio::time::timeout(Duration::from_millis(200), self.server.accept()).await;
        assert!(got.is_err(), "a refused object reached accept()");
    }
}

/// A raw header that decodes as a valid object header of `total` bytes: keys 1, 2, 3 and an unknown
/// key 4 whose byte string pads it. Declares `n = 0`, `length = 3`.
fn padded_header(total: usize, transfer_id: [u8; 16]) -> Vec<u8> {
    let mut out = vec![0xa4, 0x01, 0x50];
    out.extend_from_slice(&transfer_id);
    out.extend_from_slice(&[0x02, 0x00, 0x03, 0x03, 0x04]);
    let pad = total - out.len() - 2;
    out.extend_from_slice(&[0x58, u8::try_from(pad).unwrap()]);
    out.resize(out.len() + pad, 0);
    assert_eq!(out.len(), total);
    out
}

/// Sends an invalid header alone (no body) and expects `accept()` to stay empty and the connection to
/// close with code 2.
async fn expect_refused(harness: &Harness, header: &[u8]) {
    let conn = harness.connect().await;
    let mut send = conn.open_uni().await.unwrap();
    let _ = send.write_all(header).await;
    let _ = send.finish();
    let closed = tokio::time::timeout(Duration::from_secs(2), conn.closed())
        .await
        .unwrap();
    assert!(
        matches!(&closed, ConnectionError::ApplicationClosed(f) if f.error_code == VarInt::from_u32(2)),
        "expected application close code 2, got {closed:?}"
    );
    harness.assert_nothing_accepted().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn too_long_or_out_of_range_headers_are_refused_before_the_body() {
    let harness = Harness::new().await;
    let cases = [
        ObjectHeader {
            transfer_id: [1; 16],
            n: 0,
            length: HEAD_MAX + 1,
            ..Default::default()
        },
        ObjectHeader {
            transfer_id: [2; 16],
            n: 1,
            length: CHUNK_OBJECT_MAX + 1,
            ..Default::default()
        },
        ObjectHeader {
            transfer_id: [3; 16],
            n: CHUNKS_PER_TRANSFER + 1,
            length: 0,
            ..Default::default()
        },
    ];
    for header in cases {
        expect_refused(&harness, &header.encode()).await;
    }
}

/// Declares `length` and sends `body`; the receiver must report `Error::Length`.
async fn expect_length_error(harness: &Harness, declared: u64, body: &[u8]) {
    let header = ObjectHeader {
        transfer_id: [4; 16],
        n: 1,
        length: declared,
        ..Default::default()
    };
    let conn = harness.connect().await;
    let mut send = conn.open_uni().await.unwrap();
    send.write_all(&header.encode()).await.unwrap();
    send.write_all(body).await.unwrap();
    send.finish().unwrap();
    let object = tokio::time::timeout(Duration::from_secs(2), harness.server.accept())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(object.header.length, declared);
    let mut out = Vec::new();
    let result = object.copy_to(&mut out).await;
    assert!(
        matches!(result, Err(Error::Length)),
        "expected Error::Length, got {result:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn body_shorter_or_longer_than_length_is_a_length_error() {
    let harness = Harness::new().await;
    expect_length_error(&harness, 5, b"abc").await;
    expect_length_error(&harness, 5, b"abcdef").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn header_over_256_bytes_is_refused() {
    let harness = Harness::new().await;
    expect_refused(&harness, &padded_header(257, [7; 16])).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn header_of_exactly_256_bytes_is_accepted() {
    let harness = Harness::new().await;
    let conn = harness.connect().await;
    let mut send = conn.open_uni().await.unwrap();
    send.write_all(&padded_header(256, [7; 16])).await.unwrap();
    send.write_all(b"abc").await.unwrap();
    send.finish().unwrap();
    let object = tokio::time::timeout(Duration::from_secs(2), harness.server.accept())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(object.header.transfer_id, [7; 16]);
    assert_eq!((object.header.n, object.header.length), (0, 3));
    let mut out = Vec::new();
    assert_eq!(object.copy_to(&mut out).await.unwrap(), 3);
    assert_eq!(out, b"abc");
}

#[tokio::test(flavor = "multi_thread")]
async fn four_unfinished_streams_block_a_fifth() {
    let harness = Harness::new().await;
    let conn = harness.connect().await;
    let mut streams = Vec::new();
    for n in 0..u64::from(MAX_STREAMS) {
        let header = ObjectHeader {
            transfer_id: [5; 16],
            n,
            length: 1,
            ..Default::default()
        };
        let mut send = conn.open_uni().await.unwrap();
        send.write_all(&header.encode()).await.unwrap();
        streams.push(send);
    }
    let fifth = tokio::time::timeout(Duration::from_millis(400), conn.open_uni()).await;
    assert!(
        fifth.is_err(),
        "a fifth stream opened while four were unfinished"
    );

    let mut done = streams.pop().unwrap();
    done.write_all(b"x").await.unwrap();
    done.finish().unwrap();

    let mut pending = Vec::new();
    let mut finished = None;
    for _ in 0..MAX_STREAMS {
        let object = tokio::time::timeout(Duration::from_secs(2), harness.server.accept())
            .await
            .unwrap()
            .unwrap();
        if object.header.n == u64::from(MAX_STREAMS) - 1 {
            finished = Some(object);
            break;
        }
        pending.push(object);
    }
    let finished = finished.expect("object from the finished stream");
    assert_eq!(finished.copy_to(&mut Vec::new()).await.unwrap(), 1);

    let opened = tokio::time::timeout(Duration::from_secs(2), conn.open_uni()).await;
    assert!(opened.is_ok(), "fifth stream did not open after one ended");
    drop(pending);
}

#[tokio::test(flavor = "multi_thread")]
async fn accept_returns_none_when_the_endpoint_closes() {
    let harness = Harness::new().await;
    let closed = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        harness.server.close().await;
    };
    let accepted = async { harness.server.accept().await };
    let (accepted, ()) = tokio::join!(
        async { tokio::time::timeout(Duration::from_secs(1), accepted).await },
        closed
    );
    let accepted = accepted.expect("accept() stayed pending after close");
    assert!(accepted.is_none(), "accept() returned an object");
}
