//! Both directions on one connection (§6.2 rule 5): a dialled connection is served, and an accepted
//! connection is used to answer without dialling back.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::cast_possible_truncation,
    missing_docs
)]

use std::io::Cursor;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use hf_proto::envelope::chunk::ObjectHeader;
use hf_transport_iroh::{Allow, Config, IrohTransport};
use iroh::{EndpointAddr, EndpointId, SecretKey, TransportAddr};

fn allow_only(id: EndpointId) -> Allow {
    Allow(Arc::new(move |p| *p == id))
}

fn config(key: SecretKey, allow: Allow) -> Config {
    let mut c = Config::new(key, allow);
    c.mdns = false;
    c.port_mapping = false;
    c
}

/// Loopback address of a transport bound in this test.
fn addr_of(t: &IrohTransport) -> EndpointAddr {
    let port = t.addr().ip_addrs().next().expect("bound address").port();
    EndpointAddr::from_parts(
        t.id(),
        [TransportAddr::Ip(SocketAddr::new(
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            port,
        ))],
    )
}

fn header(n: u64, body: &[u8]) -> ObjectHeader {
    ObjectHeader {
        transfer_id: [9; 16],
        n,
        length: body.len() as u64,
        ..Default::default()
    }
}

async fn send(t: &IrohTransport, to: EndpointAddr, n: u64, body: &[u8]) {
    t.send_object(to, &header(n, body), Cursor::new(body))
        .await
        .unwrap();
}

async fn accept(t: &IrohTransport) -> (u64, Vec<u8>) {
    let obj = tokio::time::timeout(Duration::from_secs(5), t.accept())
        .await
        .unwrap()
        .expect("object");
    let n = obj.header.n;
    let mut body = Vec::new();
    obj.copy_to(&mut body).await.unwrap();
    (n, body)
}

#[tokio::test(flavor = "multi_thread")]
async fn b_without_address_for_a_answers_on_as_connection() {
    let (ka, kb) = (SecretKey::generate(), SecretKey::generate());
    let a = IrohTransport::bind(config(ka.clone(), allow_only(kb.public())))
        .await
        .unwrap();
    let b = IrohTransport::bind(config(kb.clone(), allow_only(ka.public())))
        .await
        .unwrap();

    send(&a, addr_of(&b), 0, b"hello").await;
    assert_eq!(accept(&b).await, (0, b"hello".to_vec()));

    // B knows only A's node id; it must answer on the connection A dialled.
    send(&b, EndpointAddr::from(ka.public()), 1, b"pong").await;
    assert_eq!(accept(&a).await, (1, b"pong".to_vec()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restarted_with_the_same_key_gets_answers_on_its_new_connection() {
    let (ka, kb) = (SecretKey::generate(), SecretKey::generate());
    let b = IrohTransport::bind(config(kb.clone(), allow_only(ka.public())))
        .await
        .unwrap();
    let to_b = addr_of(&b);

    let first = IrohTransport::bind(config(ka.clone(), allow_only(kb.public())))
        .await
        .unwrap();
    send(&first, to_b.clone(), 0, b"one").await;
    assert_eq!(accept(&b).await, (0, b"one".to_vec()));
    send(&b, EndpointAddr::from(ka.public()), 1, b"reply-one").await;
    assert_eq!(accept(&first).await, (1, b"reply-one".to_vec()));
    first.close().await;
    drop(first);

    let second = IrohTransport::bind(config(ka.clone(), allow_only(kb.public())))
        .await
        .unwrap();
    send(&second, to_b, 2, b"two").await;
    assert_eq!(accept(&b).await, (2, b"two".to_vec()));
    // B's next answer must reach the restarted endpoint, never the closed connection.
    send(&b, EndpointAddr::from(ka.public()), 3, b"reply-two").await;
    assert_eq!(accept(&second).await, (3, b"reply-two".to_vec()));
}

async fn send_many(t: Arc<IrohTransport>, to: EndpointAddr, base: u64, n: u64) {
    for i in 0..n {
        let body = format!("object-{}", base + i);
        send(&t, to.clone(), base + i, body.as_bytes()).await;
    }
}

async fn accept_many(t: Arc<IrohTransport>, n: u64) -> Vec<(u64, Vec<u8>)> {
    let mut got = Vec::new();
    for _ in 0..n {
        let obj = tokio::time::timeout(Duration::from_secs(10), t.accept())
            .await
            .unwrap()
            .expect("object");
        let index = obj.header.n;
        let mut body = Vec::new();
        obj.copy_to(&mut body).await.unwrap();
        got.push((index, body));
    }
    got
}

#[tokio::test(flavor = "multi_thread")]
async fn both_dial_at_once_and_every_object_arrives() {
    const N: u64 = 8;
    let (ka, kb) = (SecretKey::generate(), SecretKey::generate());
    let a = Arc::new(
        IrohTransport::bind(config(ka.clone(), allow_only(kb.public())))
            .await
            .unwrap(),
    );
    let b = Arc::new(
        IrohTransport::bind(config(kb.clone(), allow_only(ka.public())))
            .await
            .unwrap(),
    );
    let (to_a, to_b) = (addr_of(&a), addr_of(&b));

    let ((), (), got_by_b, got_by_a) = tokio::time::timeout(Duration::from_secs(20), async {
        tokio::join!(
            send_many(a.clone(), to_b, 0, N),
            send_many(b.clone(), to_a, 100, N),
            accept_many(b.clone(), N),
            accept_many(a.clone(), N),
        )
    })
    .await
    .unwrap();
    let mut got_by_b = got_by_b;
    let mut got_by_a = got_by_a;
    got_by_b.sort_unstable();
    got_by_a.sort_unstable();
    for (i, (n, body)) in got_by_b.into_iter().enumerate() {
        let i = i as u64;
        assert_eq!((n, body), (i, format!("object-{i}").into_bytes()));
    }
    for (i, (n, body)) in got_by_a.into_iter().enumerate() {
        let n_want = 100 + i as u64;
        assert_eq!((n, body), (n_want, format!("object-{n_want}").into_bytes()));
    }
    // What is left serves both ways, with no address to dial.
    send(&a, EndpointAddr::from(kb.public()), 200, b"later").await;
    assert_eq!(accept(&b).await, (200, b"later".to_vec()));
    send(&b, EndpointAddr::from(ka.public()), 201, b"later").await;
    assert_eq!(accept(&a).await, (201, b"later".to_vec()));
}
