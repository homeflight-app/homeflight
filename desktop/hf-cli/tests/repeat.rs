//! Repeating `relay set` or a pairing on a home that already paired keeps what it has: the same
//! relay leaves the card alone, and a device is listed once.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::Path;

use common::receiver::{pair, start_receiver};
use common::{dirs, home, ok_json, run, start_relay};
use hf_proto::identity::card::SignedCard;

fn state(home: &Path) -> serde_json::Value {
    common::state(home)
}

/// The `seq` of the card this home holds.
fn seq(home: &Path) -> u64 {
    let text = state(home)["card"].as_str().unwrap().to_owned();
    SignedCard::decode(&hex::decode(text).unwrap())
        .unwrap()
        .unverified()
        .seq
}

/// A file of bytes that are not all the same, so a bad copy is not the same file.
fn pattern(size: usize) -> Vec<u8> {
    (0..size)
        .map(|i| u8::try_from((i * 7 + i / 251) & 0xff).unwrap_or(0))
        .collect()
}

/// Sends `src` from `a` to `b` (named `to`) over the direct path and checks the copy.
async fn transfer(a: &Path, b: &Path, to: &str, src: &Path, dir: &Path, data: &[u8]) {
    let receiver = start_receiver(b, dir, true).await;
    let sent = ok_json(
        a,
        &["send", src.to_str().unwrap(), "--to", to, "--via", "direct"],
    )
    .await;
    assert_eq!(sent["path"], "direct", "{sent}");
    let (ok, done) = receiver.finish().await;
    assert!(ok, "the receiver failed: {done}");
    let name = src.file_name().unwrap();
    assert_eq!(std::fs::read(dir.join(name)).unwrap(), data);
}

#[tokio::test(flavor = "multi_thread")]
async fn relay_set_again_with_the_same_relay_keeps_the_pairing() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    pair(&a, &b).await;
    let card_a = state(&a)["card"].clone();
    let card_b = state(&b)["card"].clone();

    for h in [&a, &b] {
        let (ok, _, err) = run(h, &["relay", "set", &relay, "--dev"]).await;
        assert!(ok, "relay set failed: {err}");
        assert!(
            !err.contains("previous relay"),
            "the card should stay: {err}"
        );
    }
    assert_eq!(state(&a)["card"], card_a, "the card stays");
    assert_eq!(state(&b)["card"], card_b, "the card stays");

    let data = pattern(100_000);
    let file = tmp.path().join("photo.bin");
    std::fs::write(&file, &data).unwrap();
    transfer(&a, &b, "b", &file, &tmp.path().join("de_a"), &data).await;
    transfer(&b, &a, "a", &file, &tmp.path().join("de_b"), &data).await;
}

#[tokio::test]
async fn relay_set_with_another_relay_raises_seq() {
    let relay = start_relay().await;
    let other = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    pair(&a, &b).await;
    let before = state(&a);
    assert_eq!(seq(&a), 1);

    let (ok, _, err) = run(&a, &["relay", "set", &other, "--dev"]).await;
    assert!(ok, "relay set failed: {err}");
    assert!(
        err.contains("previous relay"),
        "the warning is missing: {err}"
    );
    let after = state(&a);
    assert_eq!(seq(&a), 2);
    assert_eq!(after["devices"], before["devices"]);
    assert_eq!(after["relay"]["url"], other);
}

#[tokio::test]
async fn an_old_state_with_the_iroh_relay_as_a_string_still_loads() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    let mut saved = state(&a);
    saved["iroh_relay"] = serde_json::json!("https://iroh.example");
    common::write_state(&a, &saved);

    pair(&a, &b).await;
    let after = state(&a);
    assert_eq!(after["iroh_relay"]["url"], "https://iroh.example");
    assert!(after["iroh_relay"]["pin_cert"].is_null());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_same_two_homes_pair_twice_and_list_each_other_once() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    pair(&a, &b).await;
    pair(&a, &b).await;

    assert_eq!(common::devices(&a).await, ["b"]);
    assert_eq!(common::devices(&b).await, ["a"]);

    let data = pattern(100_000);
    let file = tmp.path().join("photo.bin");
    std::fs::write(&file, &data).unwrap();
    transfer(&a, &b, "b", &file, &tmp.path().join("received"), &data).await;
}
