//! A sender killed half way leaves its transfer in `outgoing/`; `send --resume` finishes it and removes it.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use common::receiver::{pair, start_receiver};
use common::{dirs, home, ok_json, run, start_relay};
use serde_json::Value;
use tokio::process::Command;

/// A file of bytes that are not all the same, so a bad copy is not the same file.
fn pattern(size: usize) -> Vec<u8> {
    (0..size)
        .map(|i| u8::try_from((i * 7 + i / 251) & 0xff).unwrap_or(0))
        .collect()
}

/// Starts `send` in the background for `file` to `b`.
fn spawn_send(a: &Path, file: &Path) -> tokio::process::Child {
    Command::new(env!("CARGO_BIN_EXE_hf-cli"))
        .arg("--json")
        .arg("--home")
        .arg(a)
        .arg("send")
        .arg(file)
        .arg("--to")
        .arg("b")
        .arg("--via")
        .arg("direct")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap()
}

/// Kills `child` once a stored transfer has delivered at least one object; returns its id.
async fn kill_half_way(a: &Path, mut child: tokio::process::Child) -> String {
    let root = a.join("outgoing");
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Ok(entries) = std::fs::read_dir(&root) {
            for entry in entries.flatten() {
                let record = entry.path().join("record.json");
                let Ok(text) = std::fs::read_to_string(&record) else {
                    continue;
                };
                let Ok(record) = serde_json::from_str::<Value>(&text) else {
                    continue;
                };
                let delivered = record["delivered"].as_u64().unwrap_or(0);
                if record["state"] == "sending" && (1..4).contains(&delivered) {
                    let tid = entry.file_name().to_string_lossy().into_owned();
                    let _ = child.kill().await;
                    return tid;
                }
            }
        }
        let ended = child.try_wait().ok().flatten();
        assert!(
            ended.is_none(),
            "the sender ended before it was killed: {ended:?}"
        );
        assert!(
            Instant::now() < deadline,
            "the sender never stored a transfer"
        );
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_killed_sender_resumes_and_its_outgoing_folder_ends_empty() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    pair(&a, &b).await;

    // 33 MiB is just over two chunks of 16 MiB.
    let data = pattern(33 * 1024 * 1024);
    let file = tmp.path().join("big.bin");
    std::fs::write(&file, &data).unwrap();
    let dir = tmp.path().join("received");
    let receiver = start_receiver(&b, &dir, true).await;

    let child = spawn_send(&a, &file);
    let tid = kill_half_way(&a, child).await;
    let outgoing = a.join("outgoing");
    assert!(outgoing.join(&tid).is_dir(), "the killed send is stored");
    let text = std::fs::read_to_string(outgoing.join(&tid).join("record.json")).unwrap();
    let record: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        record["objects"].as_array().map(Vec::len),
        Some(3),
        "{record}"
    );

    let resumed = ok_json(&a, &["send", "--resume", &tid, "--via", "direct"]).await;
    assert_eq!(resumed["sent"], "big.bin", "{resumed}");
    assert_eq!(resumed["bytes"], data.len(), "{resumed}");
    assert_eq!(resumed["path"], "direct", "{resumed}");

    let (ok, done) = receiver.finish().await;
    assert!(ok, "the receiver failed: {done}");
    assert_eq!(done["received"], serde_json::json!(["big.bin"]), "{done}");
    assert_eq!(std::fs::read(dir.join("big.bin")).unwrap(), data);
    assert_eq!(
        std::fs::read_dir(&outgoing).unwrap().count(),
        0,
        "outgoing is empty after success"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn resuming_an_unknown_id_fails_clearly() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let id = "00000000000000000000000000000000";
    let (ok, _out, err) = run(&a, &["send", "--resume", id]).await;
    assert!(!ok, "an unknown transfer must fail: {err}");
    assert!(err.contains("no stored send"), "{err}");
    assert!(err.contains(id), "{err}");
}
