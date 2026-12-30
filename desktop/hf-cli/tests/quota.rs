//! `send` when the relay's limit for the day is spent: it says so, and when to go on.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use common::{Waiting, dirs, home, receiver::pair, run, start_env, start_relay_with};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

/// Only by the iroh relay do the two homes reach each other, besides the pipe.
const FAR: (&str, &str) = ("HF_TEST_NO_LAN", "relay");

/// Two paired homes, `b` receiving, on a relay that carries less in a day than the file has.
async fn over_the_limit(tmp: &Path) -> (PathBuf, PathBuf, Waiting) {
    let relay = start_relay_with(None, |config| {
        config.limits.free_quota = 3 << 20;
        config.iroh_relay = Some(config.origin.clone());
    });
    let relay = relay.await;
    let a = home(tmp, "a", &relay).await;
    let b = home(tmp, "b", &relay).await;
    pair(&a, &b).await;
    let dir = tmp.join("received");
    let args = ["receive", "--dir", dir.to_str().unwrap()];
    let (receiver, _) = start_env(&b, &args, &[FAR]).await;
    let file = tmp.join("big");
    std::fs::write(&file, vec![7; 5 << 20]).unwrap();
    (a, file, receiver)
}

#[tokio::test(flavor = "multi_thread")]
async fn the_pipe_ends_with_the_limit() {
    let tmp = dirs();
    let (a, file, _receiver) = over_the_limit(tmp.path()).await;
    let file = file.to_str().unwrap();
    let (ok, _, err) = run(&a, &["send", file, "--to", "b", "--via", "relay"]).await;
    assert!(!ok);
    assert!(
        err.contains("limit for today is reached; it resets at 00:00 UTC. The transfer is kept"),
        "{err}"
    );
}

/// The iroh relay says nothing: it stops carrying, and the send insists for ten minutes.
#[tokio::test(flavor = "multi_thread")]
async fn a_send_by_iroh_tells_the_limit_while_it_insists() {
    let tmp = dirs();
    let (a, file, _receiver) = over_the_limit(tmp.path()).await;
    let mut child = Command::new(env!("CARGO_BIN_EXE_hf-cli"))
        .arg("--home")
        .arg(&a)
        .arg("send")
        .arg(&file)
        .args(["--to", "b", "--via", "direct"])
        .env(FAR.0, FAR.1)
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let line = tokio::time::timeout(Duration::from_secs(50), lines.next_line());
    let line = line.await.expect("nothing was said").unwrap().unwrap();
    assert!(
        line.contains("limit for today is reached; it resets at 00:00 UTC"),
        "{line}"
    );
    assert!(child.try_wait().unwrap().is_none(), "it gave up");
}
