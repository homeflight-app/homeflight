//! The memory of `receive`: 1 GiB over the relay pipe while the child's `VmHWM` is sampled every 200 ms.
//! `--ignored`; run in release, as `scripts/verify full` does.
#![allow(clippy::unwrap_used, clippy::expect_used)]
#![cfg(target_os = "linux")] // VmHWM is a Linux /proc statistic.

mod common;

use std::fs::File;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use common::receiver::pair;
use common::{dirs, home, start_relay_with};
use serde_json::{Value, json};
use tokio::process::{Child, Command};
use tokio::time::sleep;

/// Size sent: 1 GiB, 64 chunks of 16 MiB.
const SIZE: u64 = 1024 * 1024 * 1024;
/// The peak the receiver must stay under: 200 MB.
const LIMIT_KB: u64 = 200 * 1024;

fn spawn(home: &Path, args: &[&str], out: &Path) -> Child {
    let stdout = File::create(out).unwrap();
    let stderr = File::create(out.with_extension("err")).unwrap();
    Command::new(env!("CARGO_BIN_EXE_hf-cli"))
        .arg("--json")
        .arg("--home")
        .arg(home)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr))
        .kill_on_drop(true)
        .spawn()
        .unwrap()
}

/// Waits until the receiver prints its `receiving` line.
async fn wait_receiving(out: &Path) {
    let deadline = Instant::now() + Duration::from_secs(30);
    let ready =
        |line: &str| serde_json::from_str::<Value>(line).is_ok_and(|v| v["receiving"] == true);
    loop {
        if std::fs::read_to_string(out)
            .unwrap_or_default()
            .lines()
            .any(ready)
        {
            return;
        }
        assert!(Instant::now() < deadline, "the receiver never started");
        sleep(Duration::from_millis(10)).await;
    }
}

/// Samples `VmHWM` of `pid` every 200 ms into `peak` until `stop` is set.
fn sampler(pid: u32, peak: Arc<AtomicU64>, stop: Arc<AtomicBool>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        while !stop.load(Ordering::Relaxed) {
            if let Ok(text) = std::fs::read_to_string(format!("/proc/{pid}/status"))
                && let Some(kb) = text
                    .lines()
                    .find_map(|l| l.strip_prefix("VmHWM:"))
                    .and_then(|l| l.split_whitespace().next())
                    .and_then(|n| n.parse::<u64>().ok())
            {
                peak.fetch_max(kb, Ordering::Relaxed);
            }
            sleep(Duration::from_millis(200)).await;
        }
    })
}

/// Waits for a child to end, then reads its last JSON line.
async fn finish(child: &mut Child, out: &Path, what: &str) -> Value {
    let status = tokio::time::timeout(Duration::from_mins(10), child.wait())
        .await
        .expect("a CLI child did not finish")
        .unwrap();
    let err = std::fs::read_to_string(out.with_extension("err")).unwrap_or_default();
    assert!(status.success(), "the {what} failed ({status}): {err}");
    let text = std::fs::read_to_string(out).unwrap();
    let line = text
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("null");
    serde_json::from_str(line).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "sends 1 GiB through the relay pipe; run in release"]
async fn one_gib_peaks_under_200_mb() {
    // 1 GiB through the default 200 MiB/day free quota would be refused.
    let relay = start_relay_with(None, |config| config.limits.free_quota = 4 << 30).await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    pair(&a, &b).await;
    let file = tmp.path().join("big.bin");
    let handle = File::create(&file).unwrap();
    handle.set_len(SIZE).unwrap();
    drop(handle);
    let dir = tmp.path().join("received");
    std::fs::create_dir_all(&dir).unwrap();

    let recv_out = tmp.path().join("recv.out");
    let mut receiver = spawn(
        &b,
        &["receive", "--dir", dir.to_str().unwrap(), "--once"],
        &recv_out,
    );
    wait_receiving(&recv_out).await;
    let peak = Arc::new(AtomicU64::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let guard = sampler(receiver.id().unwrap(), Arc::clone(&peak), Arc::clone(&stop));

    let send_out = tmp.path().join("send.out");
    let mut sender = spawn(
        &a,
        &[
            "send",
            file.to_str().unwrap(),
            "--to",
            "b",
            "--via",
            "relay",
        ],
        &send_out,
    );
    let sent = finish(&mut sender, &send_out, "sender").await;
    assert_eq!(sent["path"], "relay", "{sent}");
    assert_eq!(sent["bytes"], SIZE, "{sent}");
    assert_eq!(sent["confirmed"], true, "{sent}");
    let answer = finish(&mut receiver, &recv_out, "receiver").await;
    stop.store(true, Ordering::Relaxed);
    let _ = guard.await;

    assert_eq!(answer["received"], json!(["big.bin"]), "{answer}");
    assert_eq!(answer["bytes"], SIZE, "{answer}");
    assert_eq!(std::fs::metadata(dir.join("big.bin")).unwrap().len(), SIZE);
    let kb = peak.load(Ordering::Relaxed);
    eprintln!("receiver peak: {} MiB ({kb} kB)", kb / 1024);
    assert!(kb < LIMIT_KB, "the receiver peaked at {} MiB", kb / 1024);
}
