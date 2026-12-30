//! The relay's parts on their own (limits, store, pairs, config)
//! and on watches that find no push permit.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "pipe_client/mod.rs"]
mod client;
mod common;
#[path = "fake_push/mod.rs"]
mod push;

use std::fmt::Write as _;
use std::net::{IpAddr, Ipv6Addr};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use client::{Source, connected, mailbox_hex, offline, rig, send, token_header};
use common::config;
use hf_crypto::keys::PushSigningKey;
use hf_crypto::push::PushSecret;
use hf_proto::Error;
use hf_proto::common::Ext;
use hf_proto::push::{PushKey, PushKeys, PushOutcome};
use hf_proto::relay::{TokenUpdate, WatchRequest};
use hf_relay::config::Config;
use hf_relay::limits::Limits;
use hf_relay::pairs::Pairs;
use hf_relay::state::{Clock, State};
use hf_relay::store::Store;
use push::{fake_push, wake_token};

const ALL_EQUAL_RECIPIENT: &str = "age1qyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqs3290gq";

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut out = String::new();
    for b in bytes {
        write!(&mut out, "{b:02x}").unwrap();
    }
    out
}

fn list_hex(signer: &PushSigningKey, recipient: &str, issued: u64, not_after: u64) -> String {
    let list = PushKeys {
        keys: vec![PushKey {
            key_id: 1,
            recipient: recipient.to_owned(),
            not_after,
            ext: Ext::default(),
        }],
        issued,
        ext: Ext::default(),
    };
    encode_hex(&signer.sign(list).encode())
}

fn production_hex(hex: &str) -> Result<Config, String> {
    let text =
        format!("origin = \"https://relay.test\"\ndirect = true\npush_keys_hex = \"{hex}\"\n");
    Config::load(&text, [])
}

const NOW: u64 = common::START;

fn v6(a: u16, b: u16, c: u16, d: u16) -> IpAddr {
    IpAddr::V6(Ipv6Addr::new(a, b, c, d, 0, 0, 0, 1))
}

#[test]
fn a_flood_from_two_48s_leaves_held_keys_and_other_48s_alone() {
    let mut c = config();
    c.limits.registrations_per_ip_hour = 3;
    c.limits.max_tracked = 100;
    let limits = Limits::new(&c.limits);
    let held = v6(0x2a00, 1, 1, 1);
    assert!(limits.check_registration(held, NOW).is_ok());
    for i in 0..3000u16 {
        _ = limits.check_registration(v6(0x2a01, 0, i % 2, i), NOW);
    }
    let offender = v6(0x2a01, 0, 1, 9999);
    assert_eq!(
        limits.check_registration(offender, NOW),
        Err(Error::RateLimited)
    );
    let kept = (0..2)
        .filter(|_| limits.check_registration(held, NOW).is_ok())
        .count();
    let fresh = (0..90u16)
        .filter(|i| limits.check_registration(v6(0x2a02, *i, 0, 0), NOW).is_ok())
        .count();
    eprintln!(
        "after 3000 /64s from two /48s, held key kept {kept} of 2, fresh /48s registered {fresh} of 90"
    );
    assert_eq!((kept, fresh), (2, 90));
}

#[test]
fn a_48_has_one_pairing_allowance_for_all_its_64s() {
    let mut c = config();
    c.limits.pair_per_ip_hour = 2;
    let limits = Limits::new(&c.limits);
    let home = (0..10u16)
        .flat_map(|i| [i, i])
        .filter(|i| limits.check_pair(v6(0x2a03, 7, 7, *i), NOW).is_ok())
        .count();
    assert_eq!(home, 8, "4 x 2 for the whole /48");
    assert!(
        limits.check_pair(v6(0x2a03, 7, 8, 0), NOW).is_ok(),
        "another /48"
    );
    let v4: IpAddr = "198.51.100.7".parse().unwrap();
    let passed = (0..5)
        .filter(|_| limits.check_pair(v4, NOW).is_ok())
        .count();
    assert_eq!(passed, 2);
}

fn update(add: std::ops::Range<u32>) -> TokenUpdate {
    TokenUpdate {
        add: add
            .map(|i| {
                let mut h = [0; 32];
                h[..4].copy_from_slice(&i.to_be_bytes());
                h
            })
            .collect(),
        ..TokenUpdate::default()
    }
}

#[test]
fn the_store_refuses_bad_token_updates_unchanged_and_its_holders_are_not_evicted() {
    let c = config();
    let store = Store::new(&c.mailbox, 5000);
    let (a, b) = ([1; 16], [2; 16]);
    store.update_tokens(a, &update(0..10)).unwrap();
    assert_eq!(
        store.update_tokens(a, &update(10..4200)),
        Err(Error::BadRequest)
    );
    assert!(
        store.token_known(&a, &update(0..1).add[0]),
        "an oversized update changes nothing"
    );
    store.update_tokens(b, &update(0..4000)).unwrap();
    assert_eq!(
        store.update_tokens(a, &update(100..2000)),
        Err(Error::RateLimited),
        "store budget"
    );
    let mut c = config();
    c.limits.max_mailboxes = 2;
    let (clock, time) = Clock::manual(NOW);
    let s = State::new(c, clock).unwrap();
    s.register(a, [1; 32]).unwrap();
    s.store
        .put(a, ([7; 16], 0), vec![1, 2, 3].into(), NOW)
        .unwrap();
    time.store(NOW + 10, Ordering::Relaxed);
    s.register(b, [2; 32]).unwrap();
    s.register([3; 16], [3; 32]).unwrap();
    assert!(s.is_registered(&a), "the mailbox holding objects stays");
    assert!(!s.is_registered(&b), "the oldest other idle one goes");
}

#[test]
fn production_refuses_an_expired_key_list() {
    let signer = PushSigningKey::generate().unwrap();
    let now = unix_now();
    let expired = list_hex(
        &signer,
        &PushSecret::generate(1).recipient(),
        now - 100,
        now - 10,
    );
    assert!(production_hex(&expired).is_err());
    for bad in ["", "zz", "00", "0102"] {
        assert!(production_hex(bad).is_err(), "{bad}");
    }
    let dev_key = list_hex(&signer, ALL_EQUAL_RECIPIENT, now, now + 86_400);
    assert!(production_hex(&dev_key).is_err(), "all-equal key bytes");
}

#[test]
fn production_refuses_the_development_signer() {
    let signer = PushSigningKey::from_seed(&hf_relay::keys::DEV_SIGNER_SEED);
    let now = unix_now();
    let hex = list_hex(
        &signer,
        &PushSecret::generate(1).recipient(),
        now,
        now + 86_400,
    );
    assert!(production_hex(&hex).is_err());
}

#[test]
fn production_accepts_a_real_list() {
    let signer = PushSigningKey::generate().unwrap();
    let now = unix_now();
    let hex = list_hex(
        &signer,
        &PushSecret::generate(1).recipient(),
        now,
        now + 365 * 86_400,
    );
    let config = production_hex(&hex).unwrap();
    assert!(hf_relay::keys::Keys::new(&config, now).is_ok());
}

#[test]
fn production_needs_trusted_proxies_on_any_address_unless_direct() {
    let signer = PushSigningKey::generate().unwrap();
    let now = unix_now();
    let hex = list_hex(
        &signer,
        &PushSecret::generate(1).recipient(),
        now,
        now + 86_400,
    );
    let keys = format!("push_keys_hex = \"{hex}\"\n");
    let base = format!("origin = \"https://relay.test\"\nlisten = \"0.0.0.0:8080\"\n{keys}");
    assert!(
        Config::load(&base, []).is_err(),
        "a public listener with an empty list"
    );
    assert!(Config::load(&format!("direct = true\n{base}"), []).is_ok());
    assert!(Config::load(&format!("trusted_proxies = [\"10.0.0.2\"]\n{base}"), []).is_ok());
}

#[test]
fn a_late_seat_leaves_the_new_channel_on_its_nameplate_alone() {
    let pairs = Arc::new(Pairs::new(10));
    let name = "AAAAAAAAAAAAAAAAAAAAAA";
    let old = pairs.join(name, true, NOW, 10).unwrap();
    let new = pairs.join(name, true, NOW + 11, 10).unwrap();
    drop(old);
    assert_eq!(
        pairs.len(),
        1,
        "the late seat did not remove the new channel"
    );
    let second = pairs.join(name, true, NOW + 12, 10).unwrap();
    assert!(second.second && new.peer().is_some());
}

async fn watch(r: &client::Rig, who: &hf_crypto::keys::MailboxKey, tag: u8) {
    let body = WatchRequest {
        expires: NOW + 3600,
        token: Some(wake_token(tag)),
        ..WatchRequest::default()
    };
    let path = format!("/v1/watch/{}", mailbox_hex(who));
    let res = send(
        r.server.addr,
        "POST",
        &path,
        &[token_header(1)],
        Source::Bytes(body.encode()),
    )
    .await;
    assert_eq!(res.status, 202);
}

#[tokio::test]
async fn a_watch_without_a_push_permit_and_one_rate_limited_are_tried_again_while_live() {
    let fake = fake_push(PushOutcome::Sent).await;
    let url = fake.url.clone();
    let r = rig(|c| {
        c.push_url = Some(url);
        c.limits.push_concurrency = 1;
    })
    .await;
    let who = offline(&r, 1).await;
    watch(&r, &who, 5).await;
    watch(&r, &who, 6).await;
    let _dev = connected(&r, 1, &[1]).await;
    let settle = || tokio::time::sleep(Duration::from_millis(200));
    settle().await;
    assert_eq!(fake.count(), 1, "one permit: one push now");
    hf_relay::routes::watch::retry(&r.server.state);
    settle().await;
    assert_eq!(
        fake.count(),
        2,
        "the one without a permit was not marked tried"
    );
    assert!(r.server.state.watches.is_empty());
    fake.set(PushOutcome::RateLimited);
    watch(&r, &who, 7).await;
    hf_relay::routes::watch::retry(&r.server.state);
    settle().await;
    hf_relay::routes::watch::retry(&r.server.state);
    settle().await;
    assert_eq!(fake.count(), 3, "rate limited: not again within 10 minutes");
    r.server.time.fetch_add(601, Ordering::Relaxed);
    hf_relay::routes::watch::retry(&r.server.state);
    settle().await;
    assert_eq!(
        fake.count(),
        4,
        "again after 10 minutes, the mailbox still live"
    );
}
