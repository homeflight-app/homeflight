//! Capabilities, owner requests, rate limits and bounded memory (wire.md §8.3, §8.13, §8.15).
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::net::{IpAddr, Ipv4Addr};
use std::sync::atomic::Ordering;

use axum::body::{Body, to_bytes};
use axum::http::{HeaderMap, HeaderValue, Request, StatusCode, Uri};
use common::{ORIGIN, START, config};
use hf_crypto::keys::{MailboxKey, Signer};
use hf_crypto::{ids, kdf, verify};
use hf_proto::Error;
use hf_proto::push::PushKeys;
use hf_proto::relay::{Capabilities, RelayError};
use hf_relay::routes::{self, owner};
use hf_relay::state::{Clock, State};
use tower::ServiceExt;

fn state(
    config: hf_relay::config::Config,
) -> (
    std::sync::Arc<State>,
    std::sync::Arc<std::sync::atomic::AtomicU64>,
) {
    let (clock, time) = Clock::manual(START);
    (State::new(config, clock).unwrap(), time)
}

async fn get(state: &std::sync::Arc<State>, path: &str) -> (StatusCode, Vec<u8>) {
    let req = Request::get(path).body(Body::empty()).unwrap();
    let res = routes::router(state.clone()).oneshot(req).await.unwrap();
    let status = res.status();
    (
        status,
        to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec(),
    )
}

#[tokio::test]
async fn capabilities_matches_the_spec_with_the_mailbox_disabled() {
    let mut c = config();
    c.iroh_relay = Some("https://iroh.relay.test".into());
    let (s, _) = state(c.clone());
    let (status, body) = get(&s, "/v1/capabilities").await;
    assert_eq!(status, StatusCode::OK);
    let caps = Capabilities::decode(&body).unwrap();
    assert_eq!(caps.versions, [1]);
    assert!(!caps.mailbox);
    assert_eq!(
        (caps.pow.memory_kib, caps.pow.iterations, caps.pow.bits),
        (8, 1, 6)
    );
    assert_eq!(
        caps.limits.mailbox_transfer_max, None,
        "key 5 only with the mailbox"
    );
    assert_eq!(caps.limits.pipe_wait, c.limits.pipe_wait_secs);
    assert_eq!(caps.limits.free_quota, c.limits.free_quota);
    assert_eq!(caps.iroh_relay.as_deref(), Some("https://iroh.relay.test"));
    let keys: &PushKeys = caps.push_keys.unverified();
    assert_eq!(keys.keys.len(), 1);
}

#[tokio::test]
async fn unknown_routes_are_404() {
    let (s, _) = state(config());
    assert_eq!(get(&s, "/v1/nothing").await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_server_mailbox_is_off_by_default_and_env_overrides_apply() {
    // The mailbox can be enabled (tests/mailbox_store.rs); only the default is off.
    assert!(!hf_relay::config::Config::default().mailbox.enabled);
    let env = [
        ("HF_RELAY__POW__BITS".into(), "3".into()),
        ("HF_RELAY__DEV".into(), "true".into()),
    ];
    let c = hf_relay::config::Config::load("", env).unwrap();
    assert_eq!(c.pow.bits, 3);
}

fn signed(key: &MailboxKey, time: u64, path: &str, body: &[u8]) -> HeaderMap {
    let auth = key.sign_owner_request("POST", path, ORIGIN, time, &kdf::hash(body));
    let mut h = HeaderMap::new();
    for (name, value) in auth.headers() {
        h.insert(name, HeaderValue::from_str(&value).unwrap());
    }
    h
}

fn check(
    s: &State,
    h: &HeaderMap,
    key: &MailboxKey,
    body: &[u8],
) -> Result<(), hf_relay::error::ApiError> {
    let id = ids::mailbox_id(&key.public());
    let uri: Uri = "/v1/watch/x?a=1".parse().unwrap();
    owner::authenticate(s, "POST", &uri, h, body, &id)
}

#[test]
fn owner_requests_are_checked() {
    let (s, time) = state(config());
    let key = MailboxKey::generate().unwrap();
    let id = ids::mailbox_id(&key.public());
    let path = "/v1/watch/x?a=1";
    let h = signed(&key, START, path, b"body");
    assert_eq!(
        check(&s, &h, &key, b"body").unwrap_err().code,
        Error::NotFound
    );
    s.register(id, key.public()).unwrap();
    check(&s, &h, &key, b"body").unwrap();
    // The body is part of what is signed.
    assert_eq!(
        check(&s, &h, &key, b"other").unwrap_err().code,
        Error::AuthFailed
    );
    // Another mailbox's key does not sign for this one.
    let thief = MailboxKey::generate().unwrap();
    let forged = signed(&thief, START, path, b"body");
    assert_eq!(
        check(&s, &forged, &key, b"body").unwrap_err().code,
        Error::AuthFailed
    );
    // Clock skew over 60 s is refused, with the relay time so the device can correct itself.
    time.store(START + 61, Ordering::Relaxed);
    let e = check(&s, &h, &key, b"body").unwrap_err();
    assert_eq!((e.code, e.time), (Error::AuthFailed, Some(START + 61)));
    time.store(START + 60, Ordering::Relaxed);
    check(&s, &h, &key, b"body").unwrap();
    // The checker in hf-crypto agrees on the signed bytes.
    let auth = key.sign_owner_request("POST", path, ORIGIN, START, &kdf::hash(b"body"));
    verify::owner_request(&auth, "POST", path, ORIGIN, &kdf::hash(b"body"), &id, START).unwrap();
}

#[test]
fn a_missing_header_is_bad_request() {
    let (s, _) = state(config());
    let key = MailboxKey::generate().unwrap();
    s.register(ids::mailbox_id(&key.public()), key.public())
        .unwrap();
    let e = check(&s, &HeaderMap::new(), &key, b"").unwrap_err();
    assert_eq!(e.code, Error::BadRequest);
}

#[tokio::test]
async fn the_ip_limit_answers_429_with_a_relay_error() {
    let mut c = config();
    c.limits.ip_per_second = 1; // burst of 10
    let (s, _) = state(c);
    for _ in 0..10 {
        assert_eq!(get(&s, "/v1/capabilities").await.0, StatusCode::OK);
    }
    let (status, body) = get(&s, "/v1/capabilities").await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(RelayError::decode(&body).unwrap().code, Error::RateLimited);
}

#[test]
fn the_mailbox_limit_is_enforced() {
    let mut c = config();
    c.limits.mailbox_per_second = 1; // burst of 5
    let (s, _) = state(c);
    let key = MailboxKey::generate().unwrap();
    s.register(ids::mailbox_id(&key.public()), key.public())
        .unwrap();
    let h = signed(&key, START, "/v1/watch/x?a=1", b"");
    for _ in 0..5 {
        check(&s, &h, &key, b"").unwrap();
    }
    assert_eq!(
        check(&s, &h, &key, b"").unwrap_err().code,
        Error::RateLimited
    );
}

#[test]
fn the_registration_limit_per_ip_is_enforced() {
    let mut c = config();
    c.limits.registrations_per_ip_hour = 3;
    let (s, _) = state(c);
    let ip = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1));
    for _ in 0..3 {
        s.limits.check_registration(ip, START).unwrap();
    }
    assert_eq!(
        s.limits.check_registration(ip, START),
        Err(Error::RateLimited)
    );
    s.limits
        .check_registration(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 2)), START)
        .unwrap();
}

#[test]
fn flooding_registrations_stays_bounded() {
    let mut c = config();
    c.limits.max_mailboxes = 100;
    c.limits.max_tracked = 200;
    let (s, time) = state(c);
    let mut refused = 0;
    for i in 0..5000u32 {
        let mut key = [0u8; 32];
        key[..4].copy_from_slice(&i.to_be_bytes());
        refused += usize::from(s.register(ids::mailbox_id(&key), key).is_err());
        let mut nonce = [0u8; 16];
        nonce[..4].copy_from_slice(&i.to_be_bytes());
        _ = s.use_challenge(nonce, START);
        let ip = IpAddr::V4(Ipv4Addr::from(i));
        _ = s.limits.check_ip(ip, START);
        _ = s.limits.check_registration(ip, START);
        _ = s.limits.check_mailbox(ids::mailbox_id(&key));
        let (mailboxes, challenges) = s.sizes();
        assert!(mailboxes <= 100 && challenges <= 200 && s.limits.tracked() <= 3 * (200 + 256));
    }
    assert_eq!(refused, 0, "a full table evicts its oldest idle mailbox");
    // Past their TTL, mailboxes without a connection and used challenges are forgotten.
    time.store(START + 31 * 24 * 3600, Ordering::Relaxed);
    s.sweep();
    assert_eq!(s.sizes(), (0, 0));
}
