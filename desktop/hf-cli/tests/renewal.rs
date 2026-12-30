//! A sender fetches the peer's current prekey when the paired card is 30 days old, and an offline peer
//! whose prekey is too old gives a clear error (C2-S1, K2b).
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::{Path, PathBuf};

use common::{dirs, ok_json, ok_json_env, run, start, start_env, start_relay};
use serde_json::json;

/// Thirty days before now: the age at which no card's prekey can be sealed to.
const OLD: &[(&str, &str)] = &[("HF_CLI_TEST_NOW_OFFSET", "-2592000")];

/// A file of bytes that are not all the same, so a bad copy is not the same file.
fn pattern(size: usize) -> Vec<u8> {
    (0..size)
        .map(|i| u8::try_from((i * 7 + i / 251) & 0xff).unwrap_or(0))
        .collect()
}

/// A home with an identity and a relay at the old clock.
async fn home_at(dir: &Path, name: &str, relay: &str) -> PathBuf {
    let home = dir.join(name);
    ok_json_env(&home, &["init", "--name", name], OLD).await;
    ok_json_env(&home, &["relay", "set", relay, "--dev"], OLD).await;
    home
}

/// Pairs `a` with `b` at the old clock, with `--yes` answering the confirmation.
async fn pair_at(a: &Path, b: &Path) {
    let (inviter, first) = start_env(a, &["pair", "invite"], OLD).await;
    let link = first["link"].as_str().unwrap().to_owned();
    let joined = ok_json_env(b, &["pair", "join", &link], OLD).await;
    assert_eq!(joined["paired"], "a");
    let (ok, done) = inviter.finish().await;
    assert!(ok, "the inviter failed: {done}");
}

/// Two paired homes whose cards and prekeys were made thirty days ago.
async fn stale_pair(tmp: &Path) -> (String, PathBuf, PathBuf) {
    let relay = start_relay().await;
    let a = home_at(tmp, "a", &relay).await;
    let b = home_at(tmp, "b", &relay).await;
    pair_at(&a, &b).await;
    (relay, a, b)
}

#[tokio::test(flavor = "multi_thread")]
async fn send_after_thirty_days_off_succeeds() {
    let tmp = dirs();
    let (_relay, a, b) = stale_pair(tmp.path()).await;
    let data = pattern(256 * 1024);
    let file = tmp.path().join("photo.bin");
    std::fs::write(&file, &data).unwrap();
    let dir = tmp.path().join("received");

    let (receiver, first) = start(&b, &["receive", "--dir", dir.to_str().unwrap(), "--once"]).await;
    assert_eq!(first["receiving"], true, "{first}");

    let sent = ok_json(&a, &["send", file.to_str().unwrap(), "--to", "b"]).await;
    assert_eq!(sent["confirmed"], true, "{sent}");
    assert_eq!(sent["bytes"], data.len());

    let (ok, done) = receiver.finish().await;
    assert!(ok, "the receiver failed: {done}");
    assert_eq!(done["received"], json!(["photo.bin"]));
    assert_eq!(std::fs::read(dir.join("photo.bin")).unwrap(), data);
}

#[tokio::test(flavor = "multi_thread")]
async fn stale_peer_that_is_offline_gives_a_clear_error() {
    let tmp = dirs();
    let (_relay, a, _b) = stale_pair(tmp.path()).await;
    let file = tmp.path().join("photo.bin");
    std::fs::write(&file, b"test data").unwrap();

    let (ok, _out, err) = run(
        &a,
        &[
            "send",
            file.to_str().unwrap(),
            "--to",
            "b",
            "--retry-for",
            "5",
        ],
    )
    .await;
    assert!(!ok, "an offline peer with a stale prekey must fail: {err}");
    assert!(
        err.contains("has not been online"),
        "the error says the peer did not answer: {err}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn via_direct_also_renews() {
    // This set-up has no iroh relay: the direct path uses the local network (mDNS), as in `transfer.rs`.
    let tmp = dirs();
    let (_relay, a, b) = stale_pair(tmp.path()).await;
    let data = pattern(256 * 1024);
    let file = tmp.path().join("photo.bin");
    std::fs::write(&file, &data).unwrap();
    let dir = tmp.path().join("received");

    let (receiver, first) = start(&b, &["receive", "--dir", dir.to_str().unwrap(), "--once"]).await;
    assert_eq!(first["receiving"], true, "{first}");

    let sent = ok_json(
        &a,
        &[
            "send",
            file.to_str().unwrap(),
            "--to",
            "b",
            "--via",
            "direct",
        ],
    )
    .await;
    assert_eq!(sent["path"], "direct", "{sent}");
    assert_eq!(sent["confirmed"], true, "{sent}");

    let (ok, done) = receiver.finish().await;
    assert!(ok, "the receiver failed: {done}");
    assert_eq!(std::fs::read(dir.join("photo.bin")).unwrap(), data);
}
