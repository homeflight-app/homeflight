//! `receive` keeps an unfinished transfer on disk and continues it after a cut or a pause.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::fs::OpenOptions;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::time::Duration;

use common::receiver::{client, pair, push_until, sealed, start_receiver};
use common::{dirs, home, start_relay};
use hf_proto::common::Id16;
use serde_json::json;

const PARTIAL_DIR: &str = ".homeflight-partial";

fn pattern(size: usize) -> Vec<u8> {
    (0..size)
        .map(|i| u8::try_from((i * 7 + i / 251) & 0xff).unwrap_or(0))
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

fn next_file(dir: &Path, tid: Id16) -> std::path::PathBuf {
    dir.join(PARTIAL_DIR)
        .join(format!("{}.next", hex::encode(tid)))
}

fn partial_file(dir: &Path, tid: Id16) -> std::path::PathBuf {
    dir.join(PARTIAL_DIR)
        .join(format!("{}-0.partial", hex::encode(tid)))
}

fn next_count(path: &Path) -> Option<u64> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

async fn kill_receiver(receiver: common::receiver::Receiver) {
    receiver.kill().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn killed_receive_resumes_from_parked_chunks() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    pair(&a, &b).await;

    let dir = tmp.path().join("received");
    let data = pattern(32 * 1024 * 1024 + 1);
    let (tid, head, chunks) = sealed(&a, "three.bin", &data);
    assert_eq!(chunks.len(), 3);

    let receiver = start_receiver(&b, &dir, true).await;
    let (transport, to) = client(&a, &b).await;
    let next = next_file(&dir, tid);
    let parked = wait_until(|| next_count(&next) == Some(1));
    push_until(
        &transport,
        &to,
        tid,
        &[(0, head), chunks[0].clone()],
        parked,
    )
    .await;
    transport.close().await;
    kill_receiver(receiver).await;

    let mut receiver = start_receiver(&b, &dir, true).await;
    let (transport, to) = client(&a, &b).await;
    let done = push_until(&transport, &to, tid, &chunks[1..], receiver.next_json()).await;
    transport.close().await;
    assert_eq!(done["received"], json!(["three.bin"]), "{done}");
    assert_eq!(done["bytes"], data.len(), "{done}");
    let (ok, _) = receiver.finish().await;
    assert!(ok, "the receiver failed");
    assert_eq!(std::fs::read(dir.join("three.bin")).unwrap(), data);
    assert!(!dir.join(PARTIAL_DIR).exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn changed_partial_file_fails_and_leaves_no_final_file() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    pair(&a, &b).await;

    let dir = tmp.path().join("received");
    let data = pattern(17 * 1024 * 1024);
    let (tid, head, chunks) = sealed(&a, "broken.bin", &data);
    assert_eq!(chunks.len(), 2);

    let receiver = start_receiver(&b, &dir, true).await;
    let (transport, to) = client(&a, &b).await;
    let next = next_file(&dir, tid);
    let parked = wait_until(|| next_count(&next) == Some(1));
    push_until(
        &transport,
        &to,
        tid,
        &[(0, head), chunks[0].clone()],
        parked,
    )
    .await;
    transport.close().await;
    kill_receiver(receiver).await;

    let partial = partial_file(&dir, tid);
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&partial)
        .unwrap();
    let mut byte = [0u8; 1];
    file.read_exact(&mut byte).unwrap();
    byte[0] ^= 0x01;
    file.seek(SeekFrom::Start(0)).unwrap();
    file.write_all(&byte).unwrap();
    drop(file);

    let receiver = start_receiver(&b, &dir, true).await;
    let (transport, to) = client(&a, &b).await;
    let (ok, _) = push_until(&transport, &to, tid, &chunks[1..], receiver.finish()).await;
    transport.close().await;
    assert!(!ok, "the receiver accepted a changed partial");
    assert!(!dir.join("broken.bin").exists());
    assert!(!dir.join(PARTIAL_DIR).exists());
}
