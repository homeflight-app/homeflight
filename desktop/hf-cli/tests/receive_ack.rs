//! `receive` answers: an `ack` lost and asked for again, a chunk that arrives bad, and a head replayed.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::{Path, PathBuf};
use std::time::Duration;

use common::receiver::{Sealed, client, pair, push, push_until, sealed, start_receiver};
use common::{dirs, home, ok_json, open_control, open_head, run, start_relay};
use hf_proto::common::{Ext, Id16};
use hf_proto::control::{ChunkRetry, Control};
use hf_transport_iroh::IrohTransport;
use serde_json::{Value, json};
use tokio::time::timeout;

async fn wait_until(mut check: impl FnMut() -> bool) {
    for _ in 0..600 {
        if check() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(check());
}

/// The names in `dir`, sorted.
fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// The transfer stored in `outgoing/`: its id, head and chunk objects.
fn stored(a: &Path) -> Sealed {
    let entry = std::fs::read_dir(a.join("outgoing")).unwrap().next();
    let dir: PathBuf = entry.unwrap().unwrap().path();
    let name = dir.file_name().unwrap().to_str().unwrap().to_owned();
    let tid: Id16 = hex::decode(name).unwrap().try_into().unwrap();
    let head = std::fs::read(dir.join("head")).unwrap();
    let spool = std::fs::read(dir.join("spool")).unwrap();
    let record: Value =
        serde_json::from_slice(&std::fs::read(dir.join("record.json")).unwrap()).unwrap();
    let objects: Vec<(u64, usize, usize)> =
        serde_json::from_value(record["objects"].clone()).unwrap();
    let chunks = objects
        .into_iter()
        .map(|(n, at, len)| (n, spool[at..at + len].to_vec()))
        .collect();
    (tid, head, chunks)
}

/// The next control that comes to `transport`, the home `a`'s, past the card the receiver greets with.
async fn next_control(a: &Path, transport: &IrohTransport) -> Control {
    loop {
        let next = timeout(Duration::from_secs(10), transport.accept()).await;
        let next = next.unwrap().unwrap();
        assert_eq!(next.header.n, 0, "a control");
        let mut bytes = Vec::new();
        next.copy_to(&mut bytes).await.unwrap();
        let control = open_control(a, &bytes);
        if !matches!(control, Control::CardUpdate(_)) {
            return control;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lost_ack_is_sent_again_on_resume_without_a_second_copy() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    pair(&a, &b).await;

    // With nobody receiving, the send is left in `outgoing/`.
    let file = tmp.path().join("note.txt");
    std::fs::write(&file, b"hello").unwrap();
    let args = ["send", file.to_str().unwrap(), "--to", "b"];
    let (ok, _, err) = run(
        &a,
        &[&args[..], &["--via", "direct", "--retry-for", "0"]].concat(),
    )
    .await;
    assert!(!ok, "{err}");

    // Its objects are pushed by hand, by someone who never reads the answer.
    let (tid, head, chunks) = stored(&a);
    let dir = tmp.path().join("received");
    let receiver = start_receiver(&b, &dir, false).await;
    let (transport, to) = client(&a, &b).await;
    push(&transport, &to, tid, 0, &head).await;
    for (n, bytes) in &chunks {
        push(&transport, &to, tid, *n, bytes).await;
    }
    wait_until(|| dir.join("note.txt").exists() && b.join("received.json").exists()).await;
    receiver.kill().await;
    transport.close().await;

    let receiver = start_receiver(&b, &dir, false).await;
    let tid = hex::encode(tid);
    let resumed = ok_json(&a, &["send", "--resume", &tid, "--via", "direct"]).await;
    assert_eq!(resumed["confirmed"], true, "{resumed}");
    assert_eq!(names(&dir), ["note.txt"]);
    receiver.kill().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chunk_bad_twice_is_asked_again_and_then_completes() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    pair(&a, &b).await;

    let dir = tmp.path().join("received");
    let mut receiver = start_receiver(&b, &dir, true).await;
    let (tid, head, chunks) = sealed(&a, "stubborn.bin", b"test data");
    let (transport, to) = client(&a, &b).await;
    push(&transport, &to, tid, 0, &head).await;
    let (n, bytes) = &chunks[0];
    let mut bad = bytes.clone();
    bad[0] ^= 0xff;
    for attempt in 1..=2 {
        push(&transport, &to, tid, *n, &bad).await;
        assert_eq!(
            next_control(&a, &transport).await,
            Control::ChunkRetry(ChunkRetry {
                transfer: tid,
                chunks: vec![*n],
                attempt,
                ext: Ext::default(),
            })
        );
    }
    let done = push_until(&transport, &to, tid, &chunks, receiver.next_json()).await;
    assert_eq!(done["received"], json!(["stubborn.bin"]));
    let (ok, _) = receiver.finish().await;
    assert!(ok, "the receiver failed");
    assert_eq!(
        std::fs::read(dir.join("stubborn.bin")).unwrap(),
        b"test data"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_head_replayed_after_a_restart_writes_nothing() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    pair(&a, &b).await;

    let dir = tmp.path().join("received");
    let (tid, head, chunks) = sealed(&a, "one.bin", b"test data");
    let mut receiver = start_receiver(&b, &dir, false).await;
    let (transport, to) = client(&a, &b).await;
    push(&transport, &to, tid, 0, &head).await;
    for (n, bytes) in &chunks {
        push(&transport, &to, tid, *n, bytes).await;
    }
    receiver.next_json().await;
    receiver.kill().await;
    transport.close().await;
    std::fs::remove_file(dir.join("one.bin")).unwrap();

    // The same head and chunk again: the `ack` again, and no file.
    let _receiver = start_receiver(&b, &dir, false).await;
    let (transport, to) = client(&a, &b).await;
    push(&transport, &to, tid, 0, &head).await;
    for (n, bytes) in &chunks {
        push(&transport, &to, tid, *n, bytes).await;
    }
    let (_, manifest_hash) = open_head(&b, &head);
    let control = next_control(&a, &transport).await;
    assert!(
        matches!(control, Control::Ack(_)),
        "not an ack: {control:?}"
    );
    if let Control::Ack(ack) = control {
        assert_eq!(ack.transfer, tid);
        assert_eq!(ack.manifest_hash, manifest_hash);
    }
    assert!(!dir.join("one.bin").exists(), "written again");
}
