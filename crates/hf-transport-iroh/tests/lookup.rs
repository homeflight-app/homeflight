//! Dialling a peer known only by its node id, found late through mDNS.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::duration_suboptimal_units,
    missing_docs
)]

use std::io::Cursor;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hf_proto::envelope::chunk::ObjectHeader;
use hf_transport_iroh::{Allow, Config, Error, IrohTransport};
use iroh::{EndpointAddr, EndpointId, SecretKey};

fn allow_only(id: EndpointId) -> Allow {
    Allow(Arc::new(move |p| *p == id))
}

fn config(key: SecretKey, allow: Allow) -> Config {
    let mut c = Config::new(key, allow);
    c.port_mapping = false;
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lookup_retries_until_the_receiver_binds() {
    let (ka, kb) = (SecretKey::generate(), SecretKey::generate());
    let a = Arc::new(
        IrohTransport::bind(config(ka.clone(), allow_only(kb.public())))
            .await
            .unwrap(),
    );
    let to = EndpointAddr::from(kb.public());
    let sender = tokio::spawn({
        let a = a.clone();
        async move { a.send_object(to, &header(), Cursor::new(b"hello")).await }
    });
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let b = IrohTransport::bind(config(kb.clone(), allow_only(ka.public())))
        .await
        .unwrap();
    let sent = tokio::time::timeout(Duration::from_secs(15), sender)
        .await
        .unwrap()
        .unwrap();
    sent.unwrap();
    let obj = tokio::time::timeout(Duration::from_secs(5), b.accept())
        .await
        .unwrap()
        .expect("object");
    let mut body = Vec::new();
    obj.copy_to(&mut body).await.unwrap();
    assert_eq!(body, b"hello");
}

#[tokio::test(flavor = "multi_thread")]
async fn mdns_off_fails_fast_without_addresses() {
    let (ka, kb) = (SecretKey::generate(), SecretKey::generate());
    let mut c = config(ka, allow_only(kb.public()));
    c.mdns = false;
    let a = IrohTransport::bind(c).await.unwrap();
    let start = Instant::now();
    let res = a
        .send_object(
            EndpointAddr::from(kb.public()),
            &header(),
            Cursor::new(b"hello"),
        )
        .await;
    assert!(matches!(res, Err(Error::Connect(_))), "{res:?}");
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "{:?}",
        start.elapsed()
    );
}
