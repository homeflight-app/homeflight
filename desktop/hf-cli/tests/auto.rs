//! `send --via auto`: direct over iroh when it works, the relay's mailbox pipe when iroh fails.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use common::{dirs, home, ok_json, run, start, start_relay};
use serde_json::{Value, json};

/// A 5 MiB file of bytes that are not all the same, so a bad copy is not the same file.
fn pattern(size: usize) -> Vec<u8> {
    (0..size)
        .map(|i| u8::try_from((i * 7 + i / 251) & 0xff).unwrap_or(0))
        .collect()
}

/// Pairs `a` with `b` by link, with `--yes` answering the confirmation.
async fn pair(a: &Path, b: &Path) {
    let (inviter, first) = start(a, &["pair", "invite"]).await;
    let link = first["link"].as_str().unwrap().to_owned();
    let joined = ok_json(b, &["pair", "join", &link]).await;
    assert_eq!(joined["paired"], "a");
    let (ok, done) = inviter.finish().await;
    assert!(ok, "the inviter failed: {done}");
}

/// Edits a home's state file.
fn edit_state(home: &Path, edit: impl FnOnce(&mut Value)) {
    let mut state = common::state(home);
    edit(&mut state);
    common::write_state(home, &state);
}

#[tokio::test(flavor = "multi_thread")]
async fn auto_goes_direct_when_both_ways_are_open() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    pair(&a, &b).await;

    let data = pattern(5 * 1024 * 1024);
    let file = tmp.path().join("photo.bin");
    std::fs::write(&file, &data).unwrap();
    let dir = tmp.path().join("received");

    let (receiver, first) = start(&b, &["receive", "--dir", dir.to_str().unwrap(), "--once"]).await;
    assert_eq!(first["receiving"], true, "{first}");

    let sent = ok_json(&a, &["send", file.to_str().unwrap(), "--to", "b"]).await;
    assert_eq!(sent["path"], "direct", "{sent}");
    assert_eq!(sent["bytes"], 5 * 1024 * 1024);

    let (ok, done) = receiver.finish().await;
    assert!(ok, "the receiver failed: {done}");
    assert_eq!(done["received"], json!(["photo.bin"]));
    assert_eq!(std::fs::read(dir.join("photo.bin")).unwrap(), data);
}

#[tokio::test(flavor = "multi_thread")]
async fn auto_falls_back_to_the_pipe_when_the_receiver_iroh_is_unreachable() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    pair(&a, &b).await;
    // Its card (signed, so a holds the old node id) cannot be edited: give b a new iroh node seed
    // instead. Its endpoint now answers only at an id a's card does not name, and the mailbox is intact.
    edit_state(&b, |state| {
        state["node"] = json!(format!("ab{}", "0".repeat(62)));
    });

    let data = pattern(5 * 1024 * 1024);
    let file = tmp.path().join("photo.bin");
    std::fs::write(&file, &data).unwrap();
    let dir = tmp.path().join("received");

    let (receiver, first) = start(&b, &["receive", "--dir", dir.to_str().unwrap(), "--once"]).await;
    assert_eq!(first["receiving"], true, "{first}");

    let started = Instant::now();
    let sent = ok_json(&a, &["send", file.to_str().unwrap(), "--to", "b"]).await;
    let elapsed = started.elapsed();
    assert_eq!(sent["path"], "relay", "{sent}");
    assert!(elapsed < Duration::from_secs(30), "took {elapsed:?}");

    let (ok, done) = receiver.finish().await;
    assert!(ok, "the receiver failed: {done}");
    assert_eq!(done["received"], json!(["photo.bin"]));
    assert_eq!(std::fs::read(dir.join("photo.bin")).unwrap(), data);
}

#[tokio::test(flavor = "multi_thread")]
async fn no_relay_and_no_iroh_fails_fast() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    pair(&a, &b).await;
    // No relay in the sender's home, so there is no mailbox to fall back to, and b is not receiving.
    edit_state(&a, |state| state["relay"] = Value::Null);

    let file = tmp.path().join("photo.bin");
    std::fs::write(&file, b"test data").unwrap();
    let started = Instant::now();
    let (ok, _out, err) = run(
        &a,
        &[
            "send",
            file.to_str().unwrap(),
            "--to",
            "b",
            "--via",
            "auto",
            "--retry-for",
            "0",
        ],
    )
    .await;
    let elapsed = started.elapsed();
    assert!(!ok, "no path can work, so the send must fail: {err}");
    assert!(elapsed < Duration::from_secs(20), "took {elapsed:?}");
    assert!(
        err.contains("transfer:"),
        "the iroh error is returned: {err}"
    );
}
