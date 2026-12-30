//! Every transfer owns its partial files: same-name transfers do not collide, an empty file arrives,
//! and no partial file nor staging folder is left behind.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::{Path, PathBuf};
use std::time::Duration;

use common::receiver::{client, pair, push, sealed, send_direct, start_receiver};
use common::{dirs, home, start_relay};
use serde_json::json;

const PARTIAL_DIR: &str = ".homeflight-partial";

fn partials(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir.join(PARTIAL_DIR)) else {
        return Vec::new();
    };
    entries
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| n.ends_with(".partial"))
        .collect()
}

async fn wait_until(mut check: impl FnMut() -> bool) {
    for _ in 0..600 {
        if check() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(check());
}

fn pattern(size: usize) -> Vec<u8> {
    (0..size)
        .map(|i| u8::try_from((i * 7 + i / 251) & 0xff).unwrap_or(0))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn same_name_transfers_both_arrive_even_when_a_third_fails() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    pair(&a, &b).await;

    let dir = tmp.path().join("received");
    let mut receiver = start_receiver(&b, &dir, false).await;
    let (transport, to) = client(&a, &b).await;

    let big = pattern(17 * 1024 * 1024);
    let (bad_tid, bad_head, bad_chunks) = sealed(&a, "a.txt", &big);
    let (tid1, head1, chunks1) = sealed(&a, "a.txt", b"one");
    let (tid2, head2, chunks2) = sealed(&a, "a.txt", b"two");

    push(&transport, &to, bad_tid, 0, &bad_head).await;
    let (n1, c1) = &bad_chunks[0];
    push(&transport, &to, bad_tid, *n1, c1).await;
    push(&transport, &to, tid1, 0, &head1).await;
    push(&transport, &to, tid2, 0, &head2).await;
    wait_until(|| partials(&dir).len() == 3).await;

    let (n2, c2) = &bad_chunks[1];
    let mut bad = c2.clone();
    bad[0] ^= 0xff;
    for _ in 0..3 {
        push(&transport, &to, bad_tid, *n2, &bad).await;
    }
    wait_until(|| partials(&dir).len() == 2).await;
    assert!(!dir.join("a.txt").exists());

    let (n, bytes) = &chunks1[0];
    push(&transport, &to, tid1, *n, bytes).await;
    let (n, bytes) = &chunks2[0];
    push(&transport, &to, tid2, *n, bytes).await;
    transport.close().await;

    let first = receiver.next_json().await;
    assert_eq!(first["received"], json!(["a.txt"]), "{first}");
    let second = receiver.next_json().await;
    assert_eq!(second["received"], json!(["a (2).txt"]), "{second}");
    assert_eq!(std::fs::read(dir.join("a.txt")).unwrap(), b"one");
    assert_eq!(std::fs::read(dir.join("a (2).txt")).unwrap(), b"two");
    let mut entries: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .collect();
    entries.sort();
    assert_eq!(entries, ["a (2).txt", "a.txt"]);
    assert!(!dir.join(PARTIAL_DIR).exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn empty_file_arrives_through_send_and_receive() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    pair(&a, &b).await;

    let dir = tmp.path().join("received");
    let mut receiver = start_receiver(&b, &dir, true).await;
    let src: PathBuf = tmp.path().join("empty.txt");
    std::fs::write(&src, b"").unwrap();
    send_direct(&a, &src).await;

    let done = receiver.next_json().await;
    assert_eq!(done["received"], json!(["empty.txt"]), "{done}");
    assert_eq!(done["bytes"], 0, "{done}");
    let (ok, _) = receiver.finish().await;
    assert!(ok, "the receiver failed");
    assert_eq!(std::fs::read(dir.join("empty.txt")).unwrap(), b"");
    assert!(!dir.join(PARTIAL_DIR).exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn failed_transfer_leaves_no_partial_nor_staging_folder() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    pair(&a, &b).await;

    let dir = tmp.path().join("received");
    let mut receiver = start_receiver(&b, &dir, false).await;
    let (transport, to) = client(&a, &b).await;
    let big = pattern(17 * 1024 * 1024);
    let (tid, head, chunks) = sealed(&a, "broken.bin", &big);
    push(&transport, &to, tid, 0, &head).await;
    let (n1, c1) = &chunks[0];
    push(&transport, &to, tid, *n1, c1).await;
    wait_until(|| partials(&dir).len() == 1).await;

    let (n2, c2) = &chunks[1];
    let mut bad = c2.clone();
    bad[0] ^= 0xff;
    for _ in 0..3 {
        push(&transport, &to, tid, *n2, &bad).await;
    }
    wait_until(|| !dir.join(PARTIAL_DIR).exists()).await;
    transport.close().await;
    assert!(partials(&dir).is_empty());
    assert!(!dir.join("broken.bin").exists());
    assert!(receiver.running());
}
