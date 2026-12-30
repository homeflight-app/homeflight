//! An in-process relay (dev) and the `hf-cli` binary of this build, for the two-machine tests.
#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::missing_panics_doc,
    clippy::must_use_candidate
)]

pub mod proxy;
pub mod receiver;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use std::time::{SystemTime, UNIX_EPOCH};

use hf_crypto::envelope::{Opener, PrekeySecret, TagKey};
use hf_crypto::ids::device_id;
use hf_crypto::kdf::signed_hash;
use hf_crypto::keys::{IdentityKey, Signer};
use hf_proto::common::{Hash32, Id16};
use hf_proto::control::Control;
use hf_proto::envelope::header::Head;
use hf_relay::config::Config;
use hf_relay::state::{Clock, State};
use serde_json::Value;
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, BufReader, Lines};
use tokio::net::TcpListener;
use tokio::process::{Child, ChildStdout, Command};

/// An in-process relay on `127.0.0.1`, its `origin` its own URL, and its base URL.
pub async fn start_relay() -> String {
    start_relay_with(None, |_| {}).await
}

/// An in-process relay whose signatures cover `origin` when given (else its own URL), after `tweak`.
pub async fn start_relay_with(origin: Option<&str>, tweak: impl FnOnce(&mut Config)) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let url = format!("http://{addr}");
    let mut config = Config {
        origin: origin.map_or_else(|| url.clone(), String::from),
        ..Config::default()
    };
    // A registration that finishes at once, and no limits in the way of the test.
    config.pow.bits = 4;
    config.pow.memory_kib = 8;
    config.limits.ip_per_second = 10_000;
    config.limits.pair_per_ip_hour = 10_000;
    tweak(&mut config);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let state = State::new(config, Clock::manual(now).0).unwrap();
    tokio::spawn(hf_relay::serve(listener, Arc::clone(&state)));
    url
}

/// A home with an identity and a relay, ready to pair.
pub async fn home(dir: &Path, name: &str, relay: &str) -> PathBuf {
    let home = dir.join(name);
    ok_json(&home, &["init", "--name", name]).await;
    ok_json(&home, &["relay", "set", relay, "--dev"]).await;
    home
}

/// The state of a home as JSON, opened from its sealed file.
pub fn state(home: &Path) -> Value {
    let store = hf_core::state::FileStore::new(
        home.to_owned(),
        Arc::new(hf_core::vault::FileVault::new(home.join("master.key"))),
    );
    serde_json::to_value(hf_core::state::Store::load(&store).unwrap()).unwrap()
}

/// Replaces a home's state by an old plain `state.json`, which the next command migrates.
pub fn write_state(home: &Path, state: &Value) {
    let _ = std::fs::remove_file(home.join("state.sealed"));
    std::fs::write(home.join("state.json"), serde_json::to_vec(state).unwrap()).unwrap();
}

/// The CLI with `--json` and this home, and extra environment variables; stdout and stderr are pipes.
/// Pairing gets `--yes` to answer the confirmation.
fn command_env(home: &Path, envs: &[(&str, &str)]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_hf-cli"));
    command
        .arg("--json")
        .arg("--home")
        .arg(home)
        .env("HF_CLI_TEST_YES", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in envs {
        command.env(key, value);
    }
    command
}

fn command(home: &Path) -> Command {
    command_env(home, &[])
}

/// The arguments with `--yes` added after a `pair` subcommand.
fn with_yes(args: &[&str]) -> Vec<String> {
    let mut full: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
    if args.first() == Some(&"pair") {
        full.push("--yes".into());
    }
    full
}

/// Runs the CLI to its end with `envs` set: the exit status, stdout and stderr.
pub async fn run_env(home: &Path, args: &[&str], envs: &[(&str, &str)]) -> (bool, String, String) {
    let output = tokio::time::timeout(
        Duration::from_mins(1),
        command_env(home, envs).args(with_yes(args)).output(),
    )
    .await
    .expect("the CLI ends within 60 s")
    .unwrap();
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

/// Runs the CLI to its end: the exit status, stdout and stderr.
pub async fn run(home: &Path, args: &[&str]) -> (bool, String, String) {
    run_env(home, args, &[]).await
}

/// Runs a command that must succeed with `envs` set, and returns its JSON answer.
pub async fn ok_json_env(home: &Path, args: &[&str], envs: &[(&str, &str)]) -> Value {
    let (ok, out, err) = run_env(home, args, envs).await;
    assert!(ok, "`{args:?}` failed: {err}");
    serde_json::from_str(&out).unwrap()
}

/// Runs a command that must succeed, and returns its JSON answer.
pub async fn ok_json(home: &Path, args: &[&str]) -> Value {
    ok_json_env(home, args, &[]).await
}

/// A command that prints its link or code and then waits for the other machine.
pub struct Waiting {
    child: Child,
    lines: Lines<BufReader<ChildStdout>>,
}

/// Starts a command with `envs` set, and returns it with the first JSON line it prints (the link or the
/// digits).
pub async fn start_env(home: &Path, args: &[&str], envs: &[(&str, &str)]) -> (Waiting, Value) {
    let mut child = command_env(home, envs)
        .args(with_yes(args))
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let line = tokio::time::timeout(Duration::from_secs(20), lines.next_line())
        .await
        .expect("the first line arrives")
        .unwrap()
        .expect("stdout is open");
    let first = serde_json::from_str(&line).unwrap();
    (Waiting { child, lines }, first)
}

/// Starts a command, and returns it with the first JSON line it prints.
pub async fn start(home: &Path, args: &[&str]) -> (Waiting, Value) {
    start_env(home, args, &[]).await
}

impl Waiting {
    /// Waits for the command to end: whether it succeeded and its last JSON line.
    pub async fn finish(mut self) -> (bool, Value) {
        let mut last = Value::Null;
        loop {
            let Ok(Ok(Some(line))) =
                tokio::time::timeout(Duration::from_mins(1), self.lines.next_line()).await
            else {
                break;
            };
            last = serde_json::from_str(&line).unwrap_or(Value::Null);
        }
        let status = tokio::time::timeout(Duration::from_secs(10), self.child.wait())
            .await
            .expect("the CLI exits")
            .unwrap();
        (status.success(), last)
    }

    /// Kills it and waits until it has ended.
    pub async fn kill(mut self) {
        let _ = self.child.kill().await;
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}

/// A temporary directory of homes.
pub fn dirs() -> TempDir {
    TempDir::new().unwrap()
}

/// The names in this home's `devices`.
pub async fn devices(home: &Path) -> Vec<String> {
    let answer = ok_json(home, &["devices"]).await;
    answer["devices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["name"].as_str().unwrap().to_owned())
        .collect()
}

/// The transfer id, signed manifest hash and control map of the head `home` received.
fn opened(home: &Path, bytes: &[u8]) -> (Id16, Hash32, Option<Vec<u8>>) {
    let head = Head::receive(bytes).unwrap();
    let state = receiver::state(home);
    let text = state["prekeys"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["created"] == head.header.prekey_created)
        .unwrap()["secret"]
        .as_str()
        .unwrap()
        .to_owned();
    let prekey = PrekeySecret::from_secret(&text).unwrap();
    let identity = receiver::bytes_of(home, "identity").try_into().unwrap();
    let own = device_id(&IdentityKey::from_seed(&identity).public());
    let token: [u8; 16] = {
        let device = &state["devices"][0];
        hex::decode(device["issued"].as_str().unwrap())
            .unwrap()
            .try_into()
            .unwrap()
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let opener = Opener::open(&head, &prekey, &own, now, |_| Some(TagKey::Token(token))).unwrap();
    let manifest = opener.manifest();
    (
        manifest.transfer_id,
        signed_hash(manifest.signed()),
        manifest.control.clone(),
    )
}

/// The transfer id and signed manifest hash of the head `home` received.
pub fn open_head(home: &Path, bytes: &[u8]) -> (Id16, Hash32) {
    let (tid, hash, _) = opened(home, bytes);
    (tid, hash)
}

/// The control message in the head `home` received.
pub fn open_control(home: &Path, bytes: &[u8]) -> Control {
    let (_, _, control) = opened(home, bytes);
    Control::decode(control.as_deref().unwrap()).unwrap()
}

/// The digits of a code with its last one changed: right nameplate, wrong password.
pub fn wrong(code: &str) -> String {
    let mut chars: Vec<char> = code.chars().collect();
    let last = chars.len() - 1;
    chars[last] = if chars[last] == '9' {
        '8'
    } else {
        char::from(chars[last] as u8 + 1)
    };
    chars.into_iter().collect()
}
