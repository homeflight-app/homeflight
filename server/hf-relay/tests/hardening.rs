//! What a hostile client may try: tokens only while connected, limits by IP prefix,
//! proxy headers, per-prefix connections, frame size, proof-of-work order and production config.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "pipe_client/mod.rs"]
mod client;
mod common;

use std::net::{IpAddr, Ipv6Addr};
use std::sync::atomic::Ordering;
use std::time::Duration;

use client::{Source, connected, rig, send};
use common::{Device, config};
use futures_util::SinkExt;
use hf_crypto::ids;
use hf_crypto::keys::{MailboxKey, Signer};
use hf_proto::Error;
use hf_proto::relay::{LiveToRelay, Registration, TokenUpdate};
use hf_relay::limits::Limits;
use hf_relay::state::{Clock, State};
use tokio_tungstenite::tungstenite::Message;

const NOW: u64 = common::START;

fn id_of(seed: u8) -> [u8; 16] {
    ids::mailbox_id(&MailboxKey::from_seed(&[seed; 32]).public())
}

async fn settle() {
    tokio::time::sleep(Duration::from_millis(150)).await;
}

fn v6(prefix: u16, host: u64) -> IpAddr {
    let mut o = [0u8; 16];
    o[..2].copy_from_slice(&prefix.to_be_bytes());
    o[8..].copy_from_slice(&host.to_be_bytes());
    IpAddr::V6(Ipv6Addr::from(o))
}

#[test]
fn a_thousand_addresses_of_one_ipv6_prefix_share_one_registration_allowance() {
    let mut c = config();
    c.limits.registrations_per_ip_hour = 3;
    let limits = Limits::new(&c.limits);
    let passed = (0..1000)
        .filter(|i| limits.check_registration(v6(0x2001, *i), NOW).is_ok())
        .count();
    assert_eq!(passed, 3);
    assert!(
        limits.check_registration(v6(0x2002, 1), NOW).is_ok(),
        "another /64"
    );
    let mut c = config();
    c.limits.registrations_per_ip_hour = 3;
    c.limits.ipv6_prefix = 128;
    let limits = Limits::new(&c.limits);
    let passed = (0..1000)
        .filter(|i| limits.check_registration(v6(0x2001, *i), NOW).is_ok())
        .count();
    assert_eq!(passed, 1000, "the prefix is configurable");
}

#[test]
fn a_full_table_refuses_the_offending_prefix_and_not_everyone() {
    let mut c = config();
    c.limits.registrations_per_ip_hour = 3;
    c.limits.max_tracked = 50;
    let limits = Limits::new(&c.limits);
    for p in 0..200u16 {
        _ = limits.check_registration(v6(0x4000 + p, 1), NOW);
    }
    let offender = v6(0x5000, 1);
    let refused = (0..10)
        .filter(|_| limits.check_registration(offender, NOW) == Err(Error::RateLimited))
        .count();
    assert!(refused >= 6, "the offender is refused: {refused}");
    let others = (0..20u16)
        .filter(|p| limits.check_registration(v6(0x6000 + p, 1), NOW).is_ok())
        .count();
    assert!(others >= 17, "other prefixes still register: {others}");
}

async fn capabilities_status(addr: std::net::SocketAddr, xff: &[&str]) -> u16 {
    let headers: Vec<_> = xff
        .iter()
        .map(|v| ("X-Forwarded-For".to_owned(), (*v).to_owned()))
        .collect();
    send(
        addr,
        "GET",
        "/v1/capabilities",
        &headers,
        Source::Bytes(vec![]),
    )
    .await
    .status
}

#[tokio::test]
async fn x_forwarded_for_is_believed_only_from_the_proxy_and_by_its_last_line() {
    let proxied = |trusted: bool| {
        rig(move |c| {
            c.limits.ip_per_second = 1;
            if trusted {
                c.trusted_proxies = vec!["127.0.0.1".parse().unwrap()];
            }
        })
    };
    // Not the proxy: the header is a lie, every request is the peer's and the burst of 10 runs out.
    let r = proxied(false).await;
    let mut limited = 0;
    for i in 0..30 {
        let ip = format!("203.0.113.{i}");
        limited += usize::from(capabilities_status(r.server.addr, &[&ip]).await == 429);
    }
    assert!(limited >= 15, "untrusted peer: {limited}");
    // The proxy: distinct clients are distinct buckets.
    let r = proxied(true).await;
    for i in 0..30 {
        let ip = format!("203.0.113.{i}");
        assert_eq!(capabilities_status(r.server.addr, &[&ip]).await, 200);
    }
    // A proxy that appends its own line: the last line counts, the client's first line is ignored.
    let mut limited = 0;
    for i in 0..30 {
        let ip = format!("198.51.100.{i}");
        limited +=
            usize::from(capabilities_status(r.server.addr, &[&ip, "192.0.2.77"]).await == 429);
    }
    assert!(limited >= 15, "last line: {limited}");
}

#[tokio::test]
async fn token_hashes_live_only_while_connected_and_a_revoked_token_stays_revoked() {
    let r = rig(|_| {}).await;
    let state = &r.server.state;
    let mut dev = connected(&r, 1, &[1, 2]).await;
    let id = id_of(1);
    assert_eq!(state.token_count(&id), 2);
    dev.send(&LiveToRelay::Tokens(TokenUpdate {
        remove: vec![ids::token_hash(&client::token(1))],
        ..TokenUpdate::default()
    }))
    .await;
    settle().await;
    assert_eq!(state.token_count(&id), 1);
    drop(dev);
    settle().await;
    assert_eq!(
        (state.token_count(&id), state.token_total()),
        (0, 0),
        "dropped on disconnect"
    );
    // Back with only token 2: token 1 is not accepted again, token 2 is exactly what hello says.
    let mut d = Device::connect(&r.server, MailboxKey::from_seed(&[1; 32])).await;
    let mut hello = d.hello(None);
    hello.token_hashes = Some(vec![ids::token_hash(&client::token(2))]);
    d.send_hello(hello).await;
    assert!(d.recv().await.is_some());
    assert!(!state.token_live(&id, &ids::token_hash(&client::token(1))));
    assert!(state.token_live(&id, &ids::token_hash(&client::token(2))));
    // A replacing connection starts again from its own hello.
    let mut d2 = Device::connect(&r.server, MailboxKey::from_seed(&[1; 32])).await;
    d2.send_hello(d2.hello(None)).await;
    assert!(d2.recv().await.is_some());
    assert_eq!(state.token_count(&id), 0);
    assert_eq!(state.token_total(), 0);
}

#[tokio::test]
async fn the_token_budget_is_enforced_for_all_mailboxes_together() {
    let r = rig(|c| c.limits.max_token_hashes = 5).await;
    let state = &r.server.state;
    let _a = connected(&r, 1, &[1, 2, 3]).await;
    let mut b = Device::connect(&r.server, MailboxKey::from_seed(&[2; 32])).await;
    let solution = b.solve(&r.config);
    let mut hello = b.hello(Some(Registration::Pow(solution)));
    hello.token_hashes = Some(
        (10..13)
            .map(|t| ids::token_hash(&client::token(t)))
            .collect(),
    );
    b.send_hello(hello).await;
    assert_eq!(b.expect_error().await, Error::RateLimited);
    assert_eq!(state.token_total(), 3);
}

#[tokio::test]
async fn an_address_holds_only_its_share_of_live_connections_and_gets_them_back() {
    // Four times that for the IPv4 address of this test.
    let r = rig(|c| c.limits.connections_per_ip = 1).await;
    let url = format!("ws://{}/v1/live", r.server.addr);
    let open = || async {
        let mut req =
            tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(
                url.as_str(),
            )
            .unwrap();
        req.headers_mut()
            .insert("Sec-WebSocket-Protocol", "homeflight.v1".parse().unwrap());
        tokio_tungstenite::connect_async(req).await
    };
    let a = open().await.unwrap();
    let _others = [open().await, open().await, open().await].map(Result::unwrap);
    assert!(open().await.is_err(), "the fifth is refused");
    drop(a);
    settle().await;
    assert!(open().await.is_ok(), "the slot is free again");
}

#[tokio::test]
async fn the_upgrade_needs_the_subprotocol() {
    let r = rig(|_| {}).await;
    let url = format!("ws://{}/v1/live", r.server.addr);
    assert!(tokio_tungstenite::connect_async(url).await.is_err());
}

#[tokio::test]
async fn a_frame_over_64_kib_ends_the_connection() {
    let r = rig(|_| {}).await;
    let mut dev = connected(&r, 1, &[1]).await;
    dev.socket
        .send(Message::Binary(vec![0; 70_000].into()))
        .await
        .ok();
    assert!(dev.recv().await.is_none());
    settle().await;
    assert!(!r.server.state.is_live(&id_of(1)));
}

#[tokio::test]
async fn a_rate_limited_address_costs_no_argon2_and_no_challenge_entry() {
    let r = rig(|c| c.limits.registrations_per_ip_hour = 1).await;
    let _a = connected(&r, 1, &[]).await;
    assert_eq!(r.server.state.sizes().1, 1);
    let mut b = Device::connect(&r.server, MailboxKey::from_seed(&[2; 32])).await;
    let solution = b.solve(&r.config);
    b.send_hello(b.hello(Some(Registration::Pow(solution))))
        .await;
    assert_eq!(b.expect_error().await, Error::RateLimited);
    assert_eq!(r.server.state.sizes().1, 1, "no entry");
}

#[tokio::test]
async fn a_wrong_proof_takes_no_challenge_entry_and_a_good_one_is_used_once() {
    let r = rig(|_| {}).await;
    let mut b = Device::connect(&r.server, MailboxKey::from_seed(&[2; 32])).await;
    let mut other = Device::connect(&r.server, MailboxKey::from_seed(&[3; 32])).await;
    // A solution for a challenge this relay did not make.
    b.challenge.registration[0] ^= 1;
    let solution = b.solve(&r.config);
    b.send_hello(b.hello(Some(Registration::Pow(solution))))
        .await;
    assert_eq!(b.expect_error().await, Error::PowInvalid);
    assert_eq!(r.server.state.sizes().1, 0);
    let solution = other.solve(&r.config);
    other
        .send_hello(other.hello(Some(Registration::Pow(solution))))
        .await;
    assert!(other.recv().await.is_some());
    assert_eq!(r.server.state.sizes().1, 1);
    assert_eq!(
        r.server.state.pow_permits.available_permits(),
        r.config.limits.pow_concurrency
    );
}

#[tokio::test]
async fn a_challenge_is_not_fresh_at_exactly_five_minutes() {
    let r = rig(|_| {}).await;
    let mut d = Device::connect(&r.server, MailboxKey::from_seed(&[2; 32])).await;
    r.server.time.store(NOW + 300, Ordering::Relaxed);
    let solution = d.solve(&r.config);
    d.send_hello(d.hello(Some(Registration::Pow(solution))))
        .await;
    assert_eq!(d.expect_error().await, Error::PowInvalid);
}

#[test]
fn a_full_mailbox_table_evicts_the_oldest_idle_mailbox_and_never_a_live_one() {
    let mut c = config();
    c.limits.max_mailboxes = 2;
    let (clock, time) = Clock::manual(NOW);
    let s = State::new(c, clock).unwrap();
    let key = |n: u8| [n; 32];
    s.register(ids::mailbox_id(&key(1)), key(1)).unwrap();
    time.store(NOW + 10, Ordering::Relaxed);
    s.register(ids::mailbox_id(&key(2)), key(2)).unwrap();
    let live = s.attach(&ids::mailbox_id(&key(2)), &[]).unwrap();
    time.store(NOW + 20, Ordering::Relaxed);
    s.register(ids::mailbox_id(&key(3)), key(3)).unwrap();
    assert!(!s.is_registered(&ids::mailbox_id(&key(1))));
    assert!(s.is_registered(&ids::mailbox_id(&key(2))));
    let _keep = live;
    s.attach(&ids::mailbox_id(&key(3)), &[]).unwrap();
    assert_eq!(
        s.register(ids::mailbox_id(&key(4)), key(4)),
        Err(Error::RateLimited)
    );
}

#[tokio::test]
async fn an_unsigned_request_cannot_tell_a_registered_mailbox_from_an_unknown_one() {
    let r = rig(|_| {}).await;
    let _dev = connected(&r, 1, &[1]).await;
    let known = client::target(&MailboxKey::from_seed(&[1; 32]), &client::T, 0);
    let unknown = client::target(&MailboxKey::from_seed(&[9; 32]), &client::T, 0);
    let a = send(r.server.addr, "GET", &known, &[], Source::Bytes(vec![])).await;
    let b = send(r.server.addr, "GET", &unknown, &[], Source::Bytes(vec![])).await;
    assert_eq!(a.status, b.status);
}
