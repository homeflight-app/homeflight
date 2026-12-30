//! Free quotas on the pipe (wire.md §8.6) and the production-mode key check.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::many_single_char_names,
    clippy::format_collect
)]

#[path = "pipe_client/mod.rs"]
mod client;
mod common;

use std::sync::atomic::Ordering;

use client::{Resp, Rig, Source, T, connected, owner, put_headers, rig, send, target};
use hf_crypto::keys::MailboxKey;
use hf_proto::Error;
use hf_proto::relay::{QuotaStatusHeader, QuotaTier, RelayError};
use hf_relay::config::Config;
use hf_relay::quota::{Payer, Quotas};

const RESETS: u64 = (common::START / 86400 + 1) * 86400;

fn status(r: &Resp) -> QuotaStatusHeader {
    QuotaStatusHeader::parse(r.header("hf-quota-status").expect("HF-Quota-Status")).unwrap()
}

async fn quota_rig() -> Rig {
    rig(|c| c.limits.free_quota = 1000).await
}

/// One object moved by a connected receiver: the `PUT` answer and the `GET` answer.
async fn transfer(
    r: &Rig,
    who: &MailboxKey,
    n: u64,
    size: usize,
    put_extra: &[(String, String)],
) -> (Resp, Resp) {
    let (addr, t) = (r.server.addr, target(who, &T, n));
    let headers = put_headers(1, put_extra);
    let put =
        tokio::spawn(
            async move { send(addr, "PUT", &t, &headers, Source::Bytes(vec![3; size])).await },
        );
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    let t = target(who, &T, n);
    let get = send(
        addr,
        "GET",
        &t,
        &owner(r, who, "GET", &t, &[]),
        Source::Bytes(vec![]),
    )
    .await;
    (put.await.unwrap(), get)
}

#[tokio::test]
async fn a_repeat_of_the_same_length_is_free() {
    let r = quota_rig().await;
    let _dev = connected(&r, 1, &[1]).await;
    let who = MailboxKey::from_seed(&[1; 32]);
    let (put, _) = transfer(&r, &who, 1, 600, &[]).await;
    assert_eq!((put.status, status(&put).left), (200, 400));
    let (retry, get) = transfer(&r, &who, 1, 600, &[]).await;
    assert_eq!((retry.status, status(&retry).left), (200, 400));
    assert_eq!(get.status, 200);
    // another object does not fit in what is left
    let (other, _) = transfer(&r, &who, 2, 600, &[]).await;
    assert_eq!(other.status, 429);
}

#[test]
fn a_longer_repeat_is_charged_the_difference() {
    let mut c = Config::default();
    c.limits.free_quota = 4 << 20;
    let q = Quotas::new(&c);
    let payer = Payer::free([1; 16]);
    let (t, now) = ([7; 16], common::START);
    let left = |bytes| q.charge(&payer, (t, 1, bytes), [0; 16], now).unwrap().left;
    assert_eq!(left(1 << 20), 3 << 20);
    assert_eq!(left(4 << 20), 0, "spent 4 MiB, not 1");
    assert!(matches!(
        q.check(&payer, t, 1, 5 << 20, now),
        Err((Error::QuotaExceeded, _))
    ));
}

#[tokio::test]
async fn the_free_quota_spent_is_429_with_the_reset_and_the_status() {
    let r = quota_rig().await;
    let _dev = connected(&r, 1, &[1]).await;
    let who = MailboxKey::from_seed(&[1; 32]);
    assert_eq!(transfer(&r, &who, 1, 900, &[]).await.0.status, 200);
    let (put, _) = transfer(&r, &who, 2, 200, &[]).await;
    assert_eq!(put.status, 429);
    let s = status(&put);
    assert_eq!((s.tier, s.left, s.resets), (QuotaTier::Free, 100, RESETS));
    let body = RelayError::decode(&put_body(put).await).unwrap();
    assert_eq!(body.code, Error::QuotaExceeded);
    assert_eq!(body.retry_after, Some(RESETS - common::START));
    assert_eq!(r.server.state.quota.exhausted(common::START), [1, 0]);
}

async fn put_body(r: Resp) -> Vec<u8> {
    r.body().await
}

#[tokio::test]
async fn the_quota_resets_at_midnight() {
    let r = quota_rig().await;
    let _dev = connected(&r, 1, &[1]).await;
    let who = MailboxKey::from_seed(&[1; 32]);
    assert_eq!(transfer(&r, &who, 1, 900, &[]).await.0.status, 200);
    r.server.time.store(RESETS, Ordering::Relaxed);
    let (put, _) = transfer(&r, &who, 2, 900, &[]).await;
    assert_eq!((put.status, status(&put).left), (200, 100));
}

#[tokio::test]
async fn put_with_an_hf_quota_header_is_counted_for_the_receiver() {
    let r = quota_rig().await;
    let _dev = connected(&r, 1, &[1]).await;
    let who = MailboxKey::from_seed(&[1; 32]);
    let arbitrary = [("HF-Quota".to_owned(), "anything".to_owned())];
    let (put, get) = transfer(&r, &who, 1, 300, &arbitrary).await;
    assert_eq!(
        (put.status, status(&put).tier, status(&put).left),
        (200, QuotaTier::Free, 700)
    );
    assert_eq!(get.status, 200);
    let (put, get) = transfer(&r, &who, 2, 300, &[]).await;
    assert_eq!(
        (put.status, status(&put).tier, status(&put).left),
        (200, QuotaTier::Free, 400)
    );
    assert_eq!(get.status, 200);
}

const KEYS: &str = "push_keys_hex = \"825853a20181a3010102783e6167653174377278796576327a33727738327374646c72726570796333396e766e38366c353037387a716b6635756173647938366a703673767079377061031af4865700021af4865700584000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000\"\n";

fn load(text: &str) -> Result<Config, String> {
    Config::load(text, [])
}

#[test]
fn production_mode_refuses_development_defaults() {
    assert!(load("").is_err(), "empty config");
    let good =
        format!("origin = \"https://relay.test\"\ntrusted_proxies = [\"127.0.0.1\"]\n{KEYS}");
    assert!(load(&good).is_ok());
    let text: String = good
        .lines()
        .filter(|l| !l.starts_with("push_keys_hex"))
        .map(|l| format!("{l}\n"))
        .collect();
    assert!(load(&text).is_err(), "push_keys_hex missing");
    assert!(
        load(&format!("trusted_proxies = [\"127.0.0.1\"]\n{KEYS}")).is_err(),
        "example origin"
    );
    assert!(
        load(&format!("origin = \"https://relay.test\"\n{KEYS}")).is_err(),
        "loopback without trust_proxy"
    );
    let dev = [("HF_RELAY__DEV".to_owned(), "true".to_owned())];
    assert!(Config::load("", dev).unwrap().dev);
}

#[test]
fn production_mode_refuses_the_server_mailbox() {
    let base =
        "origin = \"https://relay.test\"\ntrusted_proxies = [\"127.0.0.1\"]\n".to_owned() + KEYS;
    let on = ("HF_RELAY__MAILBOX__ENABLED".to_owned(), "true".to_owned());
    assert!(Config::load(&base, [on]).is_err(), "by the environment");
    assert!(
        load(&format!("{base}[mailbox]\nenabled = true\n")).is_err(),
        "by the file"
    );
    assert!(!load(&base).unwrap().mailbox.enabled);
}

#[test]
fn production_mode_refuses_pow_out_of_range_and_zeros() {
    let base =
        "origin = \"https://relay.test\"\ntrusted_proxies = [\"127.0.0.1\"]\n".to_owned() + KEYS;
    assert!(load(&base).is_ok());
    for bad in [
        "[pow]\nbits = 0\n",
        "[pow]\nmemory_kib = 1000000\n",
        "[pow]\niterations = 9\n",
        "[limits]\nmax_connections = 0\n",
        "[limits]\nipv6_prefix = 0\n",
        "[timing]\nidle_secs = 0\n",
    ] {
        assert!(load(&format!("{base}{bad}")).is_err(), "{bad}");
    }
}

#[tokio::test]
async fn who_shares_an_ipv4_address_has_the_quota_of_ten_mailboxes_together() {
    let r = quota_rig().await;
    let mut held = Vec::new();
    for seed in 1..=11 {
        held.push(connected(&r, seed, &[1]).await);
        let who = MailboxKey::from_seed(&[seed; 32]);
        let (put, _) = transfer(&r, &who, u64::from(seed), 1000, &[]).await;
        // Whoever spends the whole of theirs leaves the next one's as it was, up to the tenth.
        let expected = if seed <= 10 { 200 } else { 429 };
        assert_eq!(put.status, expected, "mailbox {seed}");
    }
}

/// §10 rule 1.
#[test]
fn an_ipv6_prefix_has_the_quota_of_one_mailbox_and_an_ipv4_address_that_of_ten() {
    let q = Quotas::new(&Config::default());
    let (now, whole) = (common::START, 200 << 20);
    let spend = |ip: &str, mailbox: u8| {
        let payer = Payer::free([mailbox; 16]).with_ip(ip.parse().unwrap(), [9; 16]);
        q.charge(&payer, ([mailbox; 16], 1, whole), [0; 16], now)
            .is_ok()
    };
    let passed = |ip, first| (first..first + 20).filter(|m| spend(ip, *m)).count();
    assert_eq!(passed("2001:db8::1", 0), 1);
    assert_eq!(passed("198.51.100.7", 40), 10);
    // The same address in IPv6 form is the same bucket.
    assert_eq!(passed("::ffff:198.51.100.7", 80), 0);
}

/// §8.6 rules 1 and 4.
#[test]
fn the_default_limits_are_the_numbers_of_the_spec() {
    let l = Config::default().limits;
    assert_eq!((l.pipe_wait_secs, l.free_quota), (50, 200 << 20));
}
