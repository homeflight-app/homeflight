//! Stream timeouts and connection bookkeeping, tested against a raw peer.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use hf_proto::envelope::chunk::ObjectHeader;
use iroh::endpoint::presets::Minimal;
use iroh::endpoint::{Connection, PortmapperConfig, VarInt};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode, SecretKey, TransportAddr};
use tokio::time::timeout;

use crate::frame::TIMEOUT_CODE;
use crate::{ALPN, Allow, Config, Error, Greet, IrohTransport, MAX_STREAMS};

fn allow_only(id: EndpointId) -> Allow {
    Allow(Arc::new(move |p| *p == id))
}

mod still;

/// One on each connection, both ways; a second one is dropped and what follows it arrives.
#[tokio::test(flavor = "multi_thread")]
async fn a_connection_carries_one_greeting_each_way() {
    let harness = Harness::greeting(|_| Some(b"hello".to_vec())).await;
    let conn = harness.connect().await;
    let mut theirs = timeout(Duration::from_secs(2), conn.accept_uni())
        .await
        .unwrap()
        .unwrap();
    let said = theirs.read_to_end(1024).await.unwrap();
    assert!(said.ends_with(b"hello"));
    let more = timeout(Duration::from_millis(1500), conn.accept_uni()).await;
    assert!(more.is_err(), "greeted twice");
    for text in [b"one", b"two"] {
        let mut send = conn.open_uni().await.unwrap();
        let greeting = ObjectHeader {
            length: 3,
            ..ObjectHeader::default()
        };
        let _ = send.write_all(&greeting.encode()).await;
        let _ = send.write_all(text).await;
        let _ = send.finish();
    }
    complete(&conn, 7).await;
    let object = timeout(Duration::from_secs(2), harness.server.accept())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(object.header.n, 7);
    let peer = EndpointAddr::new(harness.peer.id());
    let kept = harness.server.greeting(&peer, |said| Some(said.to_vec()));
    let kept = timeout(Duration::from_secs(2), kept).await.unwrap();
    assert_eq!(kept.unwrap(), b"one");
}

struct Harness {
    server: IrohTransport,
    peer: Endpoint,
    addr: EndpointAddr,
}

impl Harness {
    async fn new() -> Self {
        Self::greeting(|_| None).await
    }

    async fn greeting(
        say: impl Fn(&EndpointId) -> Option<Vec<u8>> + Send + Sync + 'static,
    ) -> Self {
        let key = SecretKey::generate();
        let mut config = Config::new(SecretKey::generate(), allow_only(key.public()));
        config.mdns = false;
        config.port_mapping = false;
        config.greet = Greet(Arc::new(say));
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
}

fn header(n: u64, length: u64) -> ObjectHeader {
    ObjectHeader {
        transfer_id: [1; 16],
        n,
        length,
        ..Default::default()
    }
}

async fn complete(conn: &Connection, n: u64) {
    let mut send = conn.open_uni().await.unwrap();
    let header = header(n, 1);
    send.write_all(&header.encode()).await.unwrap();
    send.write_all(b"x").await.unwrap();
    send.finish().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn stalled_header_stream_is_stopped_and_frees_its_slot() {
    let harness = Harness::new().await;
    let conn = harness.connect().await;
    let mut streams = Vec::new();
    for _ in 0..MAX_STREAMS {
        let mut send = conn.open_uni().await.unwrap();
        send.write_all(&[0xa4, 0x01]).await.unwrap();
        streams.push(send);
    }
    assert!(
        timeout(Duration::from_millis(50), conn.open_uni())
            .await
            .is_err(),
        "a fifth stream opened while four headers were stalled"
    );
    for stream in &streams {
        let stopped = timeout(Duration::from_secs(2), stream.stopped())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stopped, Some(VarInt::from_u32(TIMEOUT_CODE)));
    }
    drop(streams);
    timeout(Duration::from_secs(2), complete(&conn, 0))
        .await
        .expect("fifth stream did not open");
    let object = timeout(Duration::from_secs(2), harness.server.accept())
        .await
        .unwrap()
        .unwrap();
    let mut out = Vec::new();
    assert_eq!(object.copy_to(&mut out).await.unwrap(), 1);
    assert_eq!(out, b"x");
}

#[tokio::test(flavor = "multi_thread")]
async fn stalled_body_stream_times_out_and_frees_its_slot() {
    let harness = Harness::new().await;
    let conn = harness.connect().await;
    let mut sends = Vec::new();
    for n in 0..u64::from(MAX_STREAMS) {
        let mut send = conn.open_uni().await.unwrap();
        send.write_all(&header(n, 4).encode()).await.unwrap();
        send.write_all(b"ab").await.unwrap();
        sends.push(send);
    }
    let mut objects = Vec::new();
    for _ in 0..MAX_STREAMS {
        objects.push(
            timeout(Duration::from_secs(2), harness.server.accept())
                .await
                .unwrap()
                .unwrap(),
        );
    }
    assert!(
        timeout(Duration::from_millis(50), conn.open_uni())
            .await
            .is_err(),
        "a fifth stream opened while four bodies were stalled"
    );
    let first = objects
        .iter()
        .position(|o| o.header.n == 0)
        .expect("object 0");
    let object = objects.remove(first);
    let result = object.copy_to(&mut Vec::new()).await;
    assert!(matches!(result, Err(Error::Timeout)), "{result:?}");
    let stopped = timeout(Duration::from_secs(2), sends[0].stopped())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stopped, Some(VarInt::from_u32(TIMEOUT_CODE)));
    drop(sends.remove(0));
    timeout(Duration::from_secs(2), complete(&conn, 9))
        .await
        .expect("fifth stream did not open");
    let object = timeout(Duration::from_secs(2), harness.server.accept())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(object.header.n, 9);
    assert_eq!(object.copy_to(&mut Vec::new()).await.unwrap(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn objects_are_accepted_in_stream_order() {
    let harness = Harness::new().await;
    let conn = harness.connect().await;
    let first_header = header(1, 1).encode();
    let mut first = conn.open_uni().await.unwrap();
    first.write_all(&first_header[..2]).await.unwrap();
    let mut second = conn.open_uni().await.unwrap();
    second.write_all(&header(2, 1).encode()).await.unwrap();
    second.write_all(b"x").await.unwrap();
    second.finish().unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    first.write_all(&first_header[2..]).await.unwrap();
    first.write_all(b"x").await.unwrap();
    first.finish().unwrap();
    let one = timeout(Duration::from_secs(2), harness.server.accept())
        .await
        .unwrap()
        .unwrap();
    let two = timeout(Duration::from_secs(2), harness.server.accept())
        .await
        .unwrap()
        .unwrap();
    assert_eq!((one.header.n, two.header.n), (1, 2));
    let mut out = Vec::new();
    one.copy_to(&mut out).await.unwrap();
    two.copy_to(&mut out).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn bidirectional_streams_are_refused() {
    let harness = Harness::new().await;
    let conn = harness.connect().await;
    assert!(
        timeout(Duration::from_millis(200), conn.open_bi())
            .await
            .is_err(),
        "a bidirectional stream opened"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn closed_connections_leave_the_map() {
    let harness = Harness::new().await;
    let conn = harness.connect().await;
    complete(&conn, 0).await;
    let object = timeout(Duration::from_secs(2), harness.server.accept())
        .await
        .unwrap()
        .unwrap();
    object.copy_to(&mut Vec::new()).await.unwrap();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
    loop {
        if harness.server.tracked_connections().await == 1 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "connection not tracked"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    conn.close(VarInt::from_u32(0), b"bye");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
    loop {
        if harness.server.tracked_connections().await == 0 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "closed connection stayed in the map"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Its 8 bytes take longer than the timeout, and none of them does.
#[tokio::test(flavor = "multi_thread")]
async fn a_body_that_comes_slowly_is_read_whole() {
    let harness = Harness::new().await;
    let conn = harness.connect().await;
    let mut send = conn.open_uni().await.unwrap();
    send.write_all(&header(1, 8).encode()).await.unwrap();
    let object = harness.server.accept().await.unwrap();
    tokio::spawn(async move {
        for _ in 0..8 {
            tokio::time::sleep(Duration::from_millis(75)).await;
            send.write_all(b"x").await.unwrap();
        }
        send.finish().unwrap();
        let _ = send.stopped().await;
    });
    assert_eq!(object.copy_to(&mut Vec::new()).await.unwrap(), 8);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_told_endpoint_binds_both_families_to_one_port() {
    let mut config = Config::new(SecretKey::generate(), Allow(Arc::new(|_| false)));
    config.told = true;
    config.port_mapping = false;
    let transport = IrohTransport::bind(config).await.unwrap();
    let (instance, port) = transport.announcement().unwrap();
    assert_eq!(instance.len(), 52);
    let addr = transport.addr();
    let ports: Vec<u16> = addr.ip_addrs().map(std::net::SocketAddr::port).collect();
    assert!(
        !ports.is_empty() && ports.iter().all(|p| *p == port),
        "{ports:?}"
    );
    transport.close().await;
    assert!(transport.announcement().is_none());
}

#[tokio::test]
async fn a_dialled_connection_is_served_while_a_refusal_is_waited_for() {
    let h = Harness::new().await;
    let port = h.peer.bound_sockets()[0].port();
    let local = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    let addr = EndpointAddr::from_parts(h.peer.id(), [TransportAddr::Ip(local)]);
    let push = async {
        let conn = h.peer.accept().await.unwrap().await.unwrap();
        complete(&conn, 0).await;
        // The connection stays up until the test ends.
        std::future::pending::<()>().await;
    };
    let object = tokio::select! {
        biased;
        object = h.server.accept() => object.unwrap(),
        dialled = h.server.connect(&addr) => panic!("not read before the wait ended: {dialled:?}"),
        () = push => unreachable!(),
    };
    assert_eq!(object.header.n, 0);
}

/// A chunk of 1 MiB to the server, which stops it unread with `code`, or drops it, as soon as its header
/// is there: what the sender is told. The stream's window takes all of it, so it is written and finished
/// while most of it is still on its way.
async fn told_after(code: Option<u32>) -> Result<(), Error> {
    let harness = Harness::new().await;
    let conn = harness.connect().await;
    let header = header(1, 1 << 20);
    let body = std::io::Cursor::new(vec![0; 1 << 20]);
    let taking = async {
        let mut object = harness.server.accept().await.unwrap();
        if let Some(code) = code {
            object.recv.stop(VarInt::from_u32(code)).unwrap();
        }
    };
    let sending = crate::frame::write_object(&conn, &header, body, Duration::from_secs(5));
    let (sent, ()) = timeout(Duration::from_secs(5), async {
        tokio::join!(sending, taking)
    })
    .await
    .unwrap();
    sent.map(|_| ())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_receiver_that_gave_up_waiting_has_not_taken_the_object() {
    let told = told_after(Some(TIMEOUT_CODE)).await;
    assert!(matches!(told, Err(Error::Timeout)), "{told:?}");
}

// What a receiver does with a chunk of a transfer it holds back: that must not be sent over and over.
#[tokio::test(flavor = "multi_thread")]
async fn an_object_dropped_unread_counts_as_taken() {
    let told = told_after(None).await;
    assert!(told.is_ok(), "{told:?}");
}
