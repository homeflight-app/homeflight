//! A tampering proxy between both homes and the relay: a changed byte never reaches `--dir`, and a cut or
//! repeated object still ends in the same file.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::{Path, PathBuf};

use common::proxy::{Proxy, Tamper};
use common::receiver::{pair, start_receiver};
use common::{dirs, home, ok_json, run};

/// A file of bytes that are not all the same, so a bad copy is not the same file.
fn pattern(size: usize) -> Vec<u8> {
    (0..size)
        .map(|i| u8::try_from((i * 7 + i / 251) & 0xff).unwrap_or(0))
        .collect()
}

/// A relay behind its proxy, and two paired homes using the proxy as their relay.
async fn setup() -> (tempfile::TempDir, PathBuf, PathBuf, Proxy) {
    let tmp = dirs();
    let proxy = Proxy::start().await;
    let a = home(tmp.path(), "a", proxy.url()).await;
    let b = home(tmp.path(), "b", proxy.url()).await;
    pair(&a, &b).await;
    (tmp, a, b, proxy)
}

/// The names in `dir`, sorted; empty when the directory does not exist.
fn entries(dir: &Path) -> Vec<String> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = read
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .collect();
    names.sort();
    names
}

/// A file of `size` bytes in `tmp` and its bytes.
fn file_of(tmp: &Path, name: &str, size: usize) -> (PathBuf, Vec<u8>) {
    let data = pattern(size);
    let file = tmp.join(name);
    std::fs::write(&file, &data).unwrap();
    (file, data)
}

/// The size of a file of one full chunk and a short last chunk: two chunks in all.
const TWO_CHUNKS: usize = 16 * 1024 * 1024 + 64 * 1024;

/// A two-chunk file in `tmp` and its bytes.
fn two_chunks(tmp: &Path, name: &str) -> (PathBuf, Vec<u8>) {
    file_of(tmp, name, TWO_CHUNKS)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chunk_changed_once_is_asked_again_and_the_file_arrives_identical() {
    let (tmp, a, b, proxy) = setup().await;
    proxy.once(2, Tamper::Flip);
    let (file, data) = two_chunks(tmp.path(), "big.bin");
    let dir = tmp.path().join("received");
    let receiver = start_receiver(&b, &dir, true).await;

    let sent = ok_json(
        &a,
        &[
            "send",
            file.to_str().unwrap(),
            "--to",
            "b",
            "--via",
            "relay",
            "--retry-for",
            "20",
        ],
    )
    .await;
    assert_eq!(sent["confirmed"], true, "{sent}");
    assert_eq!(sent["path"], "relay", "{sent}");
    assert_eq!(sent["bytes"], data.len(), "{sent}");

    let (ok, done) = receiver.finish().await;
    assert!(ok, "the receiver failed: {done}");
    assert_eq!(done["received"], serde_json::json!(["big.bin"]));
    assert_eq!(std::fs::read(dir.join("big.bin")).unwrap(), data);
    assert_eq!(entries(&dir), vec!["big.bin".to_owned()]);
    assert!(
        proxy.gets(2) >= 2,
        "the receiver did not ask for chunk 2 again: {}",
        proxy.gets(2)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chunk_changed_always_fails_both_sides_and_leaves_nothing() {
    let (tmp, a, b, proxy) = setup().await;
    proxy.always(1, Tamper::Flip);
    let file = tmp.path().join("big.bin");
    std::fs::write(&file, pattern(64 * 1024)).unwrap();
    let dir = tmp.path().join("received");
    let receiver = start_receiver(&b, &dir, true).await;

    let (ok, _out, _err) = run(
        &a,
        &[
            "send",
            file.to_str().unwrap(),
            "--to",
            "b",
            "--via",
            "relay",
            "--retry-for",
            "10",
        ],
    )
    .await;
    assert!(!ok, "the send must fail");
    let (received_ok, _) = receiver.finish().await;
    assert!(!received_ok, "the receive must fail");
    assert!(
        proxy.gets(1) >= 3,
        "fewer than three attempts at chunk 1: {}",
        proxy.gets(1)
    );
    assert!(
        entries(&dir).is_empty(),
        "left in --dir: {:?}",
        entries(&dir)
    );
    assert!(
        !dir.join(".homeflight-partial").exists(),
        "the staging folder was kept"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_changed_head_writes_nothing() {
    let (tmp, a, b, proxy) = setup().await;
    // Always: a head changed once is asked for again, and the file arrives.
    proxy.always(0, Tamper::Flip);
    let file = tmp.path().join("head.bin");
    std::fs::write(&file, b"test data").unwrap();
    let dir = tmp.path().join("received");
    let mut receiver = start_receiver(&b, &dir, true).await;

    let (ok, _out, _err) = run(
        &a,
        &[
            "send",
            file.to_str().unwrap(),
            "--to",
            "b",
            "--via",
            "relay",
            "--retry-for",
            "1",
        ],
    )
    .await;
    assert!(!ok, "the send must fail");
    assert!(
        receiver.running(),
        "receive --once stopped on a bad head: it is junk and must be skipped"
    );
    receiver.kill().await;
    assert!(
        entries(&dir).is_empty(),
        "written in --dir: {:?}",
        entries(&dir)
    );
    assert!(
        !dir.join(".homeflight-partial").exists(),
        "the staging folder was created"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_changed_last_chunk_writes_nothing() {
    let (tmp, a, b, proxy) = setup().await;
    proxy.always(2, Tamper::Flip);
    let (file, _) = two_chunks(tmp.path(), "big.bin");
    let dir = tmp.path().join("received");
    let receiver = start_receiver(&b, &dir, true).await;

    let (ok, _out, _err) = run(
        &a,
        &[
            "send",
            file.to_str().unwrap(),
            "--to",
            "b",
            "--via",
            "relay",
            "--retry-for",
            "10",
        ],
    )
    .await;
    assert!(!ok, "the send must fail");
    let (received_ok, _) = receiver.finish().await;
    assert!(!received_ok, "the receive must fail");
    assert!(
        proxy.gets(2) >= 3,
        "fewer than three attempts at chunk 2: {}",
        proxy.gets(2)
    );
    assert!(
        entries(&dir).is_empty(),
        "left in --dir: {:?}",
        entries(&dir)
    );
    assert!(
        !dir.join(".homeflight-partial").exists(),
        "the staging folder was kept"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cut_chunk_and_a_repeated_one_still_arrive_identical() {
    let (tmp, a, b, proxy) = setup().await;
    proxy.once(1, Tamper::Repeat);
    proxy.once(2, Tamper::Cut);
    let (file, data) = two_chunks(tmp.path(), "big.bin");
    let dir = tmp.path().join("received");
    let receiver = start_receiver(&b, &dir, true).await;

    let sent = ok_json(
        &a,
        &[
            "send",
            file.to_str().unwrap(),
            "--to",
            "b",
            "--via",
            "relay",
            "--retry-for",
            "60",
        ],
    )
    .await;
    assert_eq!(sent["confirmed"], true, "{sent}");
    assert_eq!(sent["path"], "relay", "{sent}");

    let (ok, done) = receiver.finish().await;
    assert!(ok, "the receiver failed: {done}");
    assert_eq!(done["received"], serde_json::json!(["big.bin"]));
    assert_eq!(std::fs::read(dir.join("big.bin")).unwrap(), data);
    assert_eq!(entries(&dir), vec!["big.bin".to_owned()]);
    assert!(
        proxy.gets(2) >= 2,
        "the receiver did not ask for the cut chunk again: {}",
        proxy.gets(2)
    );
}
