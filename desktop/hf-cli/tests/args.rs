//! The command line's own rules: `--yes` belongs to pairing, and `--to` resolves identities before names.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;
use std::process::Command;

use serde_json::json;
use tempfile::TempDir;

mod common;

/// Runs the CLI and returns whether it succeeded with its stderr.
fn run(home: &Path, args: &[&str]) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_hf-cli"))
        .arg("--json")
        .arg("--home")
        .arg(home)
        .args(args)
        .output()
        .unwrap();
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

/// A home with `devices` (identity, name, no card), made by `init` and edited.
fn home_with(dir: &Path, devices: &[(&str, &str)]) -> std::path::PathBuf {
    let home = dir.join("home");
    let (ok, err) = run(&home, &["init", "--name", "me"]);
    assert!(ok, "init failed: {err}");
    let mut state = common::state(&home);
    state["devices"] = json!(
        devices
            .iter()
            .map(|(identity, name)| json!({
                "identity": identity, "name": name, "platform": 1, "card": "", "token": "",
                "issued": ""
            }))
            .collect::<Vec<_>>()
    );
    common::write_state(&home, &state);
    home
}

#[test]
fn devices_rejects_yes() {
    let tmp = TempDir::new().unwrap();
    let home = home_with(tmp.path(), &[]);
    let (ok, err) = run(&home, &["devices", "--yes"]);
    assert!(!ok, "`devices --yes` must be rejected by clap");
    assert!(err.contains("--yes"), "clap names the flag: {err}");
}

#[test]
fn identity_prefix_wins_over_a_name() {
    let tmp = TempDir::new().unwrap();
    let identity = format!("abc12300deadbeef{}", "0".repeat(48));
    let home = home_with(
        tmp.path(),
        &[
            (&identity, "ana"),
            (
                "def4560000000000000000000000000000000000000000000000000000000000",
                "abc12300deadbeef",
            ),
        ],
    );
    let file = tmp.path().join("photo.bin");
    let (ok, err) = run(
        &home,
        &["send", file.to_str().unwrap(), "--to", "abc12300deadbeef"],
    );
    assert!(!ok, "no card, so it must fail: {err}");
    assert!(
        err.contains("no card was saved for ana"),
        "the prefix picked the identity, not the device named abc12300deadbeef: {err}"
    );
}

#[test]
fn an_ambiguous_name_fails_with_a_clear_message() {
    let tmp = TempDir::new().unwrap();
    let home = home_with(
        tmp.path(),
        &[
            (
                "1111000000000000000000000000000000000000000000000000000000000000",
                "gemela",
            ),
            (
                "2222000000000000000000000000000000000000000000000000000000000000",
                "gemela",
            ),
        ],
    );
    let file = tmp.path().join("photo.bin");
    let (ok, err) = run(&home, &["send", file.to_str().unwrap(), "--to", "gemela"]);
    assert!(!ok, "two devices with the same name must fail: {err}");
    assert!(
        err.contains("several devices are named `gemela`"),
        "the message names the ambiguity: {err}"
    );
}

#[test]
fn name_is_found_when_another_identity_starts_with_it() {
    let tmp = TempDir::new().unwrap();
    let home = home_with(
        tmp.path(),
        &[
            (
                "b000000000000000000000000000000000000000000000000000000000000000",
                "other",
            ),
            (
                "c000000000000000000000000000000000000000000000000000000000000000",
                "b",
            ),
        ],
    );
    let file = tmp.path().join("photo.bin");
    let (ok, err) = run(&home, &["send", file.to_str().unwrap(), "--to", "b"]);
    assert!(!ok, "no card, so it must fail: {err}");
    assert!(
        err.contains("no card was saved for b"),
        "the short name picked the device named b: {err}"
    );
}

#[test]
fn sixteen_hex_digits_find_by_identity_prefix() {
    let tmp = TempDir::new().unwrap();
    let identity = format!("deadbeef01234567{}", "0".repeat(48));
    let home = home_with(tmp.path(), &[(&identity, "ana")]);
    let file = tmp.path().join("photo.bin");
    let (ok, err) = run(
        &home,
        &["send", file.to_str().unwrap(), "--to", "deadbeef01234567"],
    );
    assert!(!ok, "no card, so it must fail: {err}");
    assert!(
        err.contains("no card was saved for ana"),
        "the 16-digit prefix found ana: {err}"
    );
}

#[test]
fn fifteen_hex_digits_do_not_match_an_identity() {
    let tmp = TempDir::new().unwrap();
    let identity = format!("deadbeef01234560{}", "0".repeat(48));
    let home = home_with(tmp.path(), &[(&identity, "ana")]);
    let file = tmp.path().join("photo.bin");
    let (ok, err) = run(
        &home,
        &["send", file.to_str().unwrap(), "--to", "deadbeef0123456"],
    );
    assert!(!ok, "a 15-digit prefix must not match: {err}");
    assert!(
        err.contains("no device `deadbeef0123456`"),
        "only the name counts for 15 digits: {err}"
    );
}

#[test]
fn iroh_relay_http_needs_dev() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let (ok, err) = run(&home, &["init", "--name", "me"]);
    assert!(ok, "init failed: {err}");
    let (ok, err) = run(
        &home,
        &[
            "relay",
            "set",
            "https://relay.example",
            "--iroh-relay",
            "http://127.0.0.1:9443",
        ],
    );
    assert!(!ok, "an http:// iroh relay without --dev must fail");
    assert!(err.contains("--dev"), "the message names --dev: {err}");
}

#[test]
fn n0_iroh_relay_is_refused() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let (ok, err) = run(&home, &["init", "--name", "me"]);
    assert!(ok, "init failed: {err}");
    for url in [
        "https://use1-1.relay.n0.computer",
        "https://euw1-1.relay.n0.iroh.iroh.link",
    ] {
        let (ok, err) = run(
            &home,
            &["relay", "set", "https://relay.example", "--iroh-relay", url],
        );
        assert!(!ok, "the n0 relay {url} must fail");
        assert!(err.contains("n0"), "the message names n0: {err}");
    }
}

#[test]
fn iroh_pin_cert_requires_iroh_relay() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let (ok, err) = run(&home, &["init", "--name", "me"]);
    assert!(ok, "init failed: {err}");
    let (ok, err) = run(
        &home,
        &[
            "relay",
            "set",
            "https://relay.example",
            "--iroh-pin-cert",
            "cert.der",
        ],
    );
    assert!(!ok, "--iroh-pin-cert without --iroh-relay must fail");
    assert!(
        err.contains("--iroh-relay"),
        "clap names the missing flag: {err}"
    );
}

#[test]
fn shared_sixteen_digit_prefix_asks_for_more_digits() {
    let tmp = TempDir::new().unwrap();
    let home = home_with(
        tmp.path(),
        &[
            (
                "deadbeef01234567100000000000000000000000000000000000000000000000",
                "ana",
            ),
            (
                "deadbeef01234567200000000000000000000000000000000000000000000000",
                "luis",
            ),
        ],
    );
    let file = tmp.path().join("photo.bin");
    let (ok, err) = run(
        &home,
        &["send", file.to_str().unwrap(), "--to", "deadbeef01234567"],
    );
    assert!(!ok, "a shared prefix must fail: {err}");
    assert!(
        err.contains("use more digits"),
        "the message asks for more digits: {err}"
    );
}

#[test]
fn yes_without_the_test_variable_is_refused() {
    let tmp = TempDir::new().unwrap();
    let home = home_with(tmp.path(), &[]);
    let output = Command::new(env!("CARGO_BIN_EXE_hf-cli"))
        .arg("--json")
        .arg("--home")
        .arg(&home)
        .args(["pair", "invite", "--yes"])
        .env_remove("HF_CLI_TEST_YES")
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{err}");
    assert!(
        err.contains("--yes is for tests: compare the emojis on both computers and answer y"),
        "{err}"
    );
}

#[tokio::test]
async fn relay_check_prints_capabilities() {
    let tmp = TempDir::new().unwrap();
    let relay = common::start_relay().await;
    let home = tmp.path().join("home");
    let caps = common::ok_json(&home, &["relay", "check", &relay, "--dev"]).await;
    assert_eq!(caps["versions"], json!([1]), "{caps}");
    assert_eq!(caps["mailbox"], false, "{caps}");
    assert_eq!(caps["pow"]["bits"], 4, "{caps}");
    assert_eq!(caps["push_keys"]["keys"][0]["key_id"], 1, "{caps}");
    assert_eq!(caps["limits"]["free_quota"], 200 << 20, "{caps}");
    assert!(caps["iroh_relay"].is_null(), "{caps}");
    let port = relay.rsplit(':').next().unwrap();
    let origin = format!("http://relay.test:{port}");
    let resolve = format!("relay.test:{port}:127.0.0.1");
    let caps = common::ok_json(
        &home,
        &["relay", "check", &origin, "--dev", "--resolve", &resolve],
    )
    .await;
    assert_eq!(caps["mailbox"], false, "{caps}");
}

#[test]
fn init_with_a_bad_name_creates_nothing() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    for name in [String::new(), "a".repeat(65)] {
        let (ok, err) = run(&home, &["init", "--name", &name]);
        assert!(!ok, "a name of {} bytes must fail", name.len());
        assert!(err.contains("1 to 64 bytes"), "{err}");
        assert!(!home.exists(), "nothing is created: {err}");
    }
    let (ok, err) = run(&home, &["init", "--name", "me"]);
    assert!(ok, "init failed: {err}");
}

#[test]
fn folders_are_added_listed_and_removed() {
    let tmp = TempDir::new().unwrap();
    let home = home_with(tmp.path(), &[]);
    let docs = tmp.path().join("docs");
    std::fs::create_dir(&docs).unwrap();
    let (ok, err) = run(&home, &["folders", "add", docs.to_str().unwrap()]);
    assert!(ok, "{err}");
    assert_eq!(common::state(&home)["folders"][0]["label"], "docs");
    let (ok, err) = run(&home, &["folders"]);
    assert!(ok, "{err}");
    let (ok, err) = run(&home, &["folders", "remove", "docs"]);
    assert!(ok, "{err}");
    assert_eq!(common::state(&home)["folders"], json!([]));
    let (ok, err) = run(&home, &["folders", "remove", "docs"]);
    assert!(!ok && err.contains("no folder"), "{err}");
    assert!(docs.is_dir());
}

/// The app's own file says it for the packages: no other number is told by the command line.
#[test]
fn version_is_the_apps() {
    let conf = include_str!("../../app/src-tauri/tauri.conf.json");
    let conf: serde_json::Value = serde_json::from_str(conf).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_hf-cli"))
        .arg("--version")
        .output()
        .unwrap();
    let said = String::from_utf8(output.stdout).unwrap();
    assert_eq!(
        said,
        format!("hf-cli {}\n", conf["version"].as_str().unwrap())
    );
}
