//! Registration, authentication and the live connection (wire.md §8.4, §8.5).
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::sync::atomic::Ordering;

use common::{Device, ORIGIN, config, start};
use hf_crypto::keys::{MailboxKey, Signer};
use hf_crypto::{ids, pow};
use hf_proto::Error;
use hf_proto::relay::{LiveToClient, LiveToRelay, Registration, TokenUpdate};

async fn welcome(d: &mut Device) -> hf_proto::relay::LiveWelcome {
    match d.recv().await {
        Some(LiveToClient::Welcome(w)) => Some(*w),
        _ => None,
    }
    .expect("the relay sends a welcome")
}

#[tokio::test]
async fn pow_registration_welcomes_and_the_challenge_has_the_wire_shape() {
    let c = config();
    let s = start(c.clone()).await;
    let mut d = Device::connect(&s, MailboxKey::generate().unwrap()).await;
    assert_eq!(d.challenge.time, common::START);
    assert_eq!(d.challenge.registration.len(), 40);
    let solution = d.solve(&c);
    d.send_hello(d.hello(Some(Registration::Pow(solution))))
        .await;
    let w = welcome(&mut d).await;
    let pk = d.mailbox.public();
    assert_eq!(w.quota.limit, c.limits.free_quota);
    assert!(s.state.is_registered(&ids::mailbox_id(&pk)));
}

#[tokio::test]
async fn unknown_mailbox_without_registration_is_pow_required() {
    let s = start(config()).await;
    let mut d = Device::connect(&s, MailboxKey::generate().unwrap()).await;
    d.send_hello(d.hello(None)).await;
    assert_eq!(d.expect_error().await, Error::PowRequired);
    assert!(d.recv().await.is_none(), "the relay closes");
}

#[tokio::test]
async fn a_wrong_proof_of_work_is_pow_invalid() {
    let c = config();
    let s = start(c.clone()).await;
    let mut d = Device::connect(&s, MailboxKey::generate().unwrap()).await;
    let mut solution = d.solve(&c);
    let pk = d.mailbox.public();
    loop {
        solution.nonce[15] = solution.nonce[15].wrapping_add(1);
        let out = pow::argon2_output(
            &common::params(&c),
            &pk,
            &solution.nonce,
            &solution.challenge,
        );
        if hf_proto::relay::leading_zero_bits(&out.unwrap()) < 6 {
            break;
        }
    }
    d.send_hello(d.hello(Some(Registration::Pow(solution))))
        .await;
    assert_eq!(d.expect_error().await, Error::PowInvalid);
}

#[tokio::test]
async fn an_expired_challenge_is_pow_invalid() {
    let c = config();
    let s = start(c.clone()).await;
    let mut d = Device::connect(&s, MailboxKey::generate().unwrap()).await;
    let solution = d.solve(&c);
    s.time.store(common::START + 301, Ordering::Relaxed);
    d.send_hello(d.hello(Some(Registration::Pow(solution))))
        .await;
    assert_eq!(d.expect_error().await, Error::PowInvalid);
}

#[tokio::test]
async fn a_forged_challenge_is_pow_invalid() {
    let c = config();
    let s = start(c.clone()).await;
    let mut d = Device::connect(&s, MailboxKey::generate().unwrap()).await;
    d.challenge.registration[0] ^= 1;
    let solution = d.solve(&c);
    d.send_hello(d.hello(Some(Registration::Pow(solution))))
        .await;
    assert_eq!(d.expect_error().await, Error::PowInvalid);
}

#[tokio::test]
async fn a_solved_challenge_works_once() {
    let mut c = config();
    c.limits.mailbox_ttl_secs = 1;
    let s = start(c.clone()).await;
    let key = [5; 32];
    let mut a = Device::connect(&s, MailboxKey::from_seed(&key)).await;
    let solution = a.solve(&c);
    a.send_hello(a.hello(Some(Registration::Pow(solution.clone()))))
        .await;
    welcome(&mut a).await;
    drop(a);
    // The relay forgets the mailbox (no connection, TTL passed); the same solution comes again.
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    s.time.store(common::START + 10, Ordering::Relaxed);
    s.state.sweep();
    assert_eq!(s.state.sizes().0, 0, "mailbox forgotten");
    let mut b = Device::connect(&s, MailboxKey::from_seed(&key)).await;
    b.send_hello(b.hello(Some(Registration::Pow(solution))))
        .await;
    assert_eq!(b.expect_error().await, Error::Replay);
}

#[tokio::test]
async fn reconnect_of_a_forgotten_mailbox_needs_pow() {
    let mut c = config();
    c.limits.mailbox_ttl_secs = 1;
    let s = start(c.clone()).await;
    let key = [6; 32];
    let mut first = Device::connect(&s, MailboxKey::from_seed(&key)).await;
    let solution = first.solve(&c);
    first
        .send_hello(first.hello(Some(Registration::Pow(solution))))
        .await;
    welcome(&mut first).await;
    drop(first);
    // The relay forgets the mailbox (no connection, TTL passed).
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    s.time.store(common::START + 10, Ordering::Relaxed);
    s.state.sweep();
    assert_eq!(s.state.sizes().0, 0, "mailbox forgotten");

    let mut without_pow = Device::connect(&s, MailboxKey::from_seed(&key)).await;
    without_pow.send_hello(without_pow.hello(None)).await;
    assert_eq!(without_pow.expect_error().await, Error::PowRequired);

    let mut with_pow = Device::connect(&s, MailboxKey::from_seed(&key)).await;
    let solution = with_pow.solve(&c);
    with_pow
        .send_hello(with_pow.hello(Some(Registration::Pow(solution))))
        .await;
    let w = welcome(&mut with_pow).await;
    assert_eq!(w.quota.limit, c.limits.free_quota);
    assert!(
        s.state
            .is_registered(&ids::mailbox_id(&with_pow.mailbox.public()))
    );
}

#[tokio::test]
async fn a_signature_by_another_key_is_auth_failed() {
    let c = config();
    let s = start(c.clone()).await;
    let mut d = Device::connect(&s, MailboxKey::generate().unwrap()).await;
    let solution = d.solve(&c);
    let mut hello = d.hello(Some(Registration::Pow(solution)));
    hello.sig =
        MailboxKey::generate()
            .unwrap()
            .sign_live_hello(&d.challenge.nonce, ORIGIN, &hello.node_id);
    d.send_hello(hello).await;
    assert_eq!(d.expect_error().await, Error::AuthFailed);
}

#[tokio::test]
async fn a_hello_signed_for_another_origin_is_auth_failed() {
    let s = start(config()).await;
    let mut d = Device::connect(&s, MailboxKey::generate().unwrap()).await;
    let mut hello = d.hello(None);
    hello.sig = d
        .mailbox
        .sign_live_hello(&d.challenge.nonce, "https://other", &hello.node_id);
    d.send_hello(hello).await;
    assert_eq!(d.expect_error().await, Error::AuthFailed);
}

#[tokio::test]
async fn silence_after_the_upgrade_closes_the_connection() {
    let mut c = config();
    c.timing.hello_secs = 1;
    let s = start(c).await;
    let mut d = Device::connect(&s, MailboxKey::generate().unwrap()).await;
    assert_eq!(d.expect_error().await, Error::BadRequest);
    assert!(d.recv().await.is_none());
}

async fn connected(s: &common::Server, c: &hf_relay::config::Config, seed: u8) -> Device {
    let mut d = Device::connect(s, MailboxKey::from_seed(&[seed; 32])).await;
    let hello = if s.state.is_registered(&ids::mailbox_id(&d.mailbox.public())) {
        d.hello(None)
    } else {
        d.hello(Some(Registration::Pow(d.solve(c))))
    };
    d.send_hello(hello).await;
    welcome(&mut d).await;
    d
}

#[tokio::test]
async fn a_new_connection_replaces_the_old_one() {
    let c = config();
    let s = start(c.clone()).await;
    let mut old = connected(&s, &c, 1).await;
    let _new = connected(&s, &c, 1).await;
    assert!(old.recv().await.is_none(), "the old connection is closed");
}

#[tokio::test]
async fn token_hashes_are_registered_and_capped_at_4096() {
    let c = config();
    let s = start(c.clone()).await;
    let mut d = connected(&s, &c, 2).await;
    let id = ids::mailbox_id(&d.mailbox.public());
    let batch = |from: u32| -> Vec<[u8; 32]> {
        (from..from + 1024)
            .map(|i| {
                let mut h = [0; 32];
                h[..4].copy_from_slice(&i.to_be_bytes());
                h
            })
            .collect()
    };
    for n in 0..4 {
        let add = batch(n * 1024);
        d.send(&LiveToRelay::Tokens(TokenUpdate {
            add,
            ..Default::default()
        }))
        .await;
    }
    for _ in 0..200 {
        if s.state.token_count(&id) == 4096 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(s.state.token_count(&id), 4096);
    d.send(&LiveToRelay::Tokens(TokenUpdate {
        add: batch(10_000)[..1].to_vec(),
        ..Default::default()
    }))
    .await;
    assert_eq!(d.expect_error().await, Error::BadRequest);
    // The error ends the connection, and its hashes go with it (§8.2 rule 3).
    assert!(d.recv().await.is_none());
    assert_eq!(s.state.token_count(&id), 0);
}
