//! `--via relay`: a file crosses through the relay's pipe, object by object, and nothing of the partial is
//! left behind.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::Path;

use common::{dirs, home, ok_json, start, start_relay};
use serde_json::json;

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

#[tokio::test(flavor = "multi_thread")]
async fn a_file_goes_through_the_relay_pipe() {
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

    let sent = ok_json(
        &a,
        &[
            "send",
            file.to_str().unwrap(),
            "--to",
            "b",
            "--via",
            "relay",
        ],
    )
    .await;
    assert_eq!(sent["path"], "relay", "{sent}");
    assert_eq!(sent["bytes"], 5 * 1024 * 1024);
    assert_eq!(sent["confirmed"], true, "{sent}");

    let (ok, done) = receiver.finish().await;
    assert!(ok, "the receiver failed: {done}");
    assert_eq!(std::fs::read(dir.join("photo.bin")).unwrap(), data);
    assert_eq!(done["received"], json!(["photo.bin"]));

    let names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["photo.bin"], "a partial or another file was left");
}
