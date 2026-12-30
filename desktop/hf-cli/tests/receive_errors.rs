//! `receive` survives bad objects and failed transfers, checks the transfer id, and cleans partials.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::fs::OpenOptions;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use common::receiver::{
    client, pair, push, push_all_until, push_once, push_until, sealed, send_direct, start_receiver,
};
use common::{dirs, home, start_relay};
use hf_proto::envelope::chunk::ObjectHeader;
use serde_json::json;
use tokio::time::timeout;

fn partials(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir.join(".homeflight-partial")) else {
        return Vec::new();
    };
    entries
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| n.ends_with(".partial"))
        .collect()
}

async fn wait_until(mut check: impl FnMut() -> bool) {
    for _ in 0..200 {
        if check() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(check());
}

#[tokio::test(flavor = "multi_thread")]
async fn garbage_object_then_good_transfer_keeps_receiving() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    pair(&a, &b).await;

    let dir = tmp.path().join("received");
    let mut receiver = start_receiver(&b, &dir, false).await;

    let (transport, to) = client(&a, &b).await;
    push(&transport, &to, [9; 16], 0, b"this is no envelope").await;
    transport.close().await;

    let src = tmp.path().join("good.txt");
    std::fs::write(&src, b"good data").unwrap();
    send_direct(&a, &src).await;

    let done = receiver.next_json().await;
    assert_eq!(done["received"], json!(["good.txt"]));
    assert_eq!(std::fs::read(dir.join("good.txt")).unwrap(), b"good data");
    assert!(receiver.running(), "receive ended after a bad object");
}

#[tokio::test(flavor = "multi_thread")]
async fn once_survives_junk() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    pair(&a, &b).await;

    let dir = tmp.path().join("received");
    let mut receiver = start_receiver(&b, &dir, true).await;

    let (transport, to) = client(&a, &b).await;
    push(&transport, &to, [0x42; 16], 0, b"abc").await;
    transport.close().await;

    let src = tmp.path().join("good.txt");
    std::fs::write(&src, b"good data").unwrap();
    send_direct(&a, &src).await;

    let done = receiver.next_json().await;
    assert_eq!(done["received"], json!(["good.txt"]));
    let (ok, _) = receiver.finish().await;
    assert!(ok, "receive --once failed after junk");
    assert_eq!(std::fs::read(dir.join("good.txt")).unwrap(), b"good data");
}

#[tokio::test(flavor = "multi_thread")]
async fn aborted_transfer_leaves_no_partial_and_receive_goes_on() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    pair(&a, &b).await;

    let dir = tmp.path().join("received");
    let mut receiver = start_receiver(&b, &dir, false).await;
    let big: Vec<u8> = (0..17 * 1024 * 1024)
        .map(|i| u8::try_from((i * 7 + i / 251) & 0xff).unwrap_or(0))
        .collect();
    let (tid, head, chunks) = sealed(&a, "aborted.bin", &big);
    assert_eq!(chunks.len(), 2);

    let (transport, to) = client(&a, &b).await;
    let parked = dir
        .join(".homeflight-partial")
        .join(format!("{}.next", hex::encode(tid)));
    let begun = wait_until(|| std::fs::read_to_string(&parked).is_ok_and(|n| n.trim() == "1"));
    push_until(&transport, &to, tid, &[(0, head), chunks[0].clone()], begun).await;

    let (n2, c2) = &chunks[1];
    let mut bad = c2.clone();
    bad[0] ^= 0xff;
    // No more than these: a receiver that gives up later is wrong too.
    for _ in 0..3 {
        push(&transport, &to, tid, *n2, &bad).await;
    }
    wait_until(|| partials(&dir).is_empty()).await;
    assert!(!dir.join("aborted.bin").exists());
    transport.close().await;

    let src = tmp.path().join("good.txt");
    std::fs::write(&src, b"after").unwrap();
    send_direct(&a, &src).await;
    let done = receiver.next_json().await;
    assert_eq!(done["received"], json!(["good.txt"]));
    assert_eq!(std::fs::read(dir.join("good.txt")).unwrap(), b"after");
    assert!(partials(&dir).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn object_of_another_transfer_is_ignored() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    pair(&a, &b).await;

    let dir = tmp.path().join("received");
    let mut receiver = start_receiver(&b, &dir, true).await;
    let (tid, head, chunks) = sealed(&a, "good.bin", b"test data");
    let (transport, to) = client(&a, &b).await;
    push(&transport, &to, tid, 0, &head).await;
    let (n, bytes) = &chunks[0];
    let objects = [([0x55; 16], *n, &bytes[..]), (tid, *n, &bytes[..])];
    let done = push_all_until(&transport, &to, &objects, receiver.next_json()).await;
    transport.close().await;
    assert_eq!(done["received"], json!(["good.bin"]));
    let (ok, _) = receiver.finish().await;
    assert!(ok, "the receiver failed");
    assert_eq!(std::fs::read(dir.join("good.bin")).unwrap(), b"test data");
}

#[tokio::test(flavor = "multi_thread")]
async fn receive_once_ends_with_objects_waiting() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    pair(&a, &b).await;

    let dir = tmp.path().join("received");
    let mut receiver = start_receiver(&b, &dir, true).await;
    let data: Vec<u8> = (0..16 * 1024 * 1024)
        .map(|i| u8::try_from(i & 0xff).unwrap_or(0))
        .collect();
    let (tid, head, chunks) = sealed(&a, "big.bin", &data);
    let (transport, to) = client(&a, &b).await;
    let transport = Arc::new(transport);
    push(&transport, &to, tid, 0, &head).await;
    let _ = push_once(&transport, &to, tid, chunks[0].0, &chunks[0].1).await;
    // Objects of an unknown transfer, pushed at once after the transfer: they fill the channel and
    // leave the direct task blocked sending.
    let extras: Vec<_> = (0..4)
        .map(|i| {
            let transport = Arc::clone(&transport);
            let to = to.clone();
            tokio::spawn(async move {
                let header = ObjectHeader {
                    transfer_id: [0x77; 16],
                    n: 1,
                    length: 1,
                    ..ObjectHeader::default()
                };
                let _ = timeout(
                    Duration::from_secs(5),
                    transport.send_object(
                        to,
                        &header,
                        Cursor::new(vec![u8::try_from(i).unwrap_or(0)]),
                    ),
                )
                .await;
            })
        })
        .collect();

    let done = push_until(&transport, &to, tid, &chunks, receiver.next_json()).await;
    assert_eq!(done["received"], json!(["big.bin"]));
    let (ok, _) = timeout(Duration::from_secs(10), receiver.finish())
        .await
        .expect("receive --once did not end with objects waiting");
    assert!(ok, "the receiver failed");
    for extra in &extras {
        extra.abort();
    }
    assert_eq!(std::fs::read(dir.join("big.bin")).unwrap(), data);
}

#[tokio::test(flavor = "multi_thread")]
async fn stale_partial_does_not_block_a_new_transfer() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    pair(&a, &b).await;

    let dir: PathBuf = tmp.path().join("received");
    let staging = dir.join(".homeflight-partial");
    std::fs::create_dir_all(&staging).unwrap();
    let stale = staging.join("photo.bin.partial");
    std::fs::write(&stale, b"stale").unwrap();
    OpenOptions::new()
        .write(true)
        .open(&stale)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_hours(48))
        .unwrap();

    let mut receiver = start_receiver(&b, &dir, true).await;
    let src = tmp.path().join("photo.bin");
    std::fs::write(&src, b"fresh").unwrap();
    send_direct(&a, &src).await;

    let done = receiver.next_json().await;
    assert_eq!(done["received"], json!(["photo.bin"]));
    let (ok, _) = receiver.finish().await;
    assert!(ok, "the receiver failed");
    assert_eq!(std::fs::read(dir.join("photo.bin")).unwrap(), b"fresh");
    assert!(!stale.exists());
    assert!(partials(&dir).is_empty());
}
