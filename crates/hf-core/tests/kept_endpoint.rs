//! A new card of a paired device starts the round over and leaves the direct connections as they were.
#![cfg(feature = "iroh")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::time::Duration;

use common::{delivered, options, paired_cores, send, until};
use hf_core::api::{Core, FileSource, Platform};

async fn port(core: &Core) -> u16 {
    loop {
        if let Some(said) = core.lan_announcement() {
            return said.port;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

async fn named(core: &Core, name: &str) {
    let named = async {
        while core.destinations()[0].name != name {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let named = tokio::time::timeout(Duration::from_secs(20), named).await;
    named.expect("the new card");
    // The round starts over a moment later, and takes 1.5 s at most to end.
    tokio::time::sleep(Duration::from_secs(3)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_card_of_a_peer_does_not_close_the_endpoint() {
    let (a, b, relay) = paired_cores().await;
    a.start().await;
    b.start().await;
    let (id, _) = send(&relay, &a, "first.txt").await;
    until(&a, &id, delivered).await;
    let before = port(&a).await;
    b.set_name("renamed").await.unwrap();
    named(&a, "renamed").await;
    assert_eq!(port(&a).await, before);
    let path = relay.homes.path().join("second.txt");
    std::fs::write(&path, "second").unwrap();
    let sent = a.send_files("renamed", vec![FileSource::Path(path)]).await;
    let id = sent.unwrap();
    until(&a, &id, delivered).await;
    // One removed is cut off: its connection goes with the endpoint.
    let gone = a.destinations().remove(0).id;
    a.remove_destination(&gone).await.unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_ne!(port(&a).await, before);
    a.stop().await;
    b.stop().await;
}

/// A phone in the background keeps nothing open, also after a round whose endpoint was kept; back, it is found.
#[tokio::test(flavor = "multi_thread")]
async fn a_phone_that_stops_closes_it_and_receives_once_back() {
    let (pc, phone, relay) = paired_cores().await;
    drop(phone);
    let (mut options, _steps) = options(&relay.homes.path().join("b"));
    options.platform = Platform::Ios;
    let phone = Core::open(options).unwrap();
    pc.start().await;
    phone.start().await;
    let first = port(&phone).await;
    pc.set_name("renamed").await.unwrap();
    named(&phone, "renamed").await;
    assert_eq!(port(&phone).await, first);
    for n in 0..3 {
        let bound = port(&phone).await;
        phone.stop().await;
        let freed = async {
            while std::net::UdpSocket::bind(("0.0.0.0", bound)).is_err() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        };
        let freed = tokio::time::timeout(Duration::from_secs(5), freed).await;
        freed.expect("the endpoint is still open");
        phone.start().await;
        let (id, _) = send(&relay, &pc, &format!("{n}.txt")).await;
        until(&pc, &id, delivered).await;
    }
    pc.stop().await;
    phone.stop().await;
}
