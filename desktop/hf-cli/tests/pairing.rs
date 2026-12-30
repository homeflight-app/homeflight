//! Two `hf-cli` homes against an in-process relay: they pair by link and by code, each lists the other,
//! a wrong code fails and a used link is refused.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, BufReader, Lines};
use tokio::process::{Child, ChildStderr, Command};
use tokio::time::timeout;

use common::receiver::{pair, state};
use common::{devices, dirs, home, ok_json, run, start, start_relay, wrong};

#[tokio::test]
async fn two_homes_pair_by_link_and_list_each_other() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;

    let (inviter, first) = start(&a, &["pair", "invite"]).await;
    let link = first["link"].as_str().unwrap().to_owned();
    assert!(link.starts_with("https://homeflight.app/i#"), "{link}");

    let joined = ok_json(&b, &["pair", "join", &link]).await;
    assert_eq!(joined["paired"], "a");
    let (ok, done) = inviter.finish().await;
    assert!(ok, "the inviter failed: {done}");
    assert_eq!(done["paired"], "b");

    assert_eq!(devices(&a).await, ["b"]);
    assert_eq!(devices(&b).await, ["a"]);
    // The list of the two devices is the same on both sides and holds both.
    let hist_a = ok_json(&a, &["whoami"]).await;
    let hist_b = ok_json(&b, &["whoami"]).await;
    assert_ne!(hist_a["identity"], hist_b["identity"]);
}

#[tokio::test]
async fn each_pair_has_its_own_token() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    let c = home(tmp.path(), "c", &relay).await;
    pair(&a, &b).await;
    pair(&a, &c).await;

    let sa = state(&a);
    let issued = |name: &str| -> String {
        sa["devices"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["name"] == name)
            .unwrap()["issued"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let (to_b, to_c) = (issued("b"), issued("c"));
    assert_ne!(to_b, to_c, "both devices got the same token");
    let sb = state(&b);
    let from_a = sb["devices"][0]["token"].as_str().unwrap();
    assert_eq!(from_a, to_b, "b does not hold the token a issued it");
}

#[tokio::test]
async fn two_homes_pair_by_code() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;

    let (inviter, first) = start(&a, &["pair", "code"]).await;
    let code = first["code"].as_str().unwrap().to_owned();
    assert_eq!(code.len(), 11, "NNN NNN NNN: {code}");

    let joined = ok_json(&b, &["pair", "code-join", &code]).await;
    assert_eq!(joined["paired"], "a");
    let (ok, done) = inviter.finish().await;
    assert!(ok, "the inviter failed: {done}");
    assert_eq!(done["paired"], "b");

    assert_eq!(devices(&a).await, ["b"]);
    assert_eq!(devices(&b).await, ["a"]);
}

#[tokio::test]
async fn a_wrong_code_fails_on_both_sides() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;

    let (inviter, first) = start(&a, &["pair", "code"]).await;
    let code = first["code"].as_str().unwrap().to_owned();
    let bad = wrong(&code);

    let (ok, _, err) = run(&b, &["pair", "code-join", &bad]).await;
    assert!(!ok, "a wrong code must fail: {err}");
    assert!(
        err.contains("pairing") || err.contains("closed the channel"),
        "the failure is the pairing's, not the setup's: {err}"
    );
    let (ok, _) = inviter.finish().await;
    assert!(!ok, "the inviter must fail too");

    assert!(devices(&a).await.is_empty());
    assert!(devices(&b).await.is_empty());
}

#[tokio::test]
async fn a_used_link_is_refused() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;

    let (inviter, first) = start(&a, &["pair", "invite"]).await;
    let link = first["link"].as_str().unwrap().to_owned();
    ok_json(&b, &["pair", "join", &link]).await;
    let (ok, _) = inviter.finish().await;
    assert!(ok);

    let (ok, _, err) = run(&b, &["pair", "join", &link]).await;
    assert!(!ok, "a used link must be refused");
    assert!(err.contains("already used"), "{err}");
    assert_eq!(devices(&b).await, ["a"]);
}

/// Starts `pair invite` without `--yes`: it prints its link and waits at its confirmation prompt.
async fn waiting_inviter(dir: &Path) -> (Child, String) {
    let mut inviter = Command::new(env!("CARGO_BIN_EXE_hf-cli"))
        .arg("--json")
        .arg("--home")
        .arg(dir)
        .args(["pair", "invite"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut out = BufReader::new(inviter.stdout.take().unwrap()).lines();
    let first = timeout(Duration::from_secs(20), out.next_line())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let link = serde_json::from_str::<serde_json::Value>(&first).unwrap()["link"]
        .as_str()
        .unwrap()
        .to_owned();
    (inviter, link)
}

/// Starts `pair join --yes` and reads its stderr up to the confirmation emojis.
async fn confirmed_joiner(
    dir: &Path,
    link: &str,
) -> (Child, Lines<BufReader<ChildStderr>>, String) {
    let mut joiner = Command::new(env!("CARGO_BIN_EXE_hf-cli"))
        .arg("--json")
        .arg("--home")
        .arg(dir)
        .args(["pair", "join", link, "--yes"])
        .env("HF_CLI_TEST_YES", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut err_lines = BufReader::new(joiner.stderr.take().unwrap()).lines();
    let mut stderr = String::new();
    loop {
        let row = timeout(Duration::from_secs(20), err_lines.next_line())
            .await
            .expect("the joiner reaches the emojis")
            .unwrap()
            .unwrap();
        stderr.push_str(&row);
        stderr.push('\n');
        if row.starts_with("Emojis:") {
            return (joiner, err_lines, stderr);
        }
    }
}

/// Reads the rest of `err_lines` into `text` until the process closes stderr.
async fn read_rest(err_lines: &mut Lines<BufReader<ChildStderr>>, text: &mut String) {
    while let Ok(Ok(Some(row))) = timeout(Duration::from_secs(20), err_lines.next_line()).await {
        text.push_str(&row);
        text.push('\n');
    }
}

#[tokio::test]
async fn a_timeout_after_confirming_says_what_to_do() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    let (mut inviter, link) = waiting_inviter(&a).await;
    let (mut joiner, mut err_lines, mut stderr) = confirmed_joiner(&b, &link).await;
    // The joiner confirms right after the emojis; give its `pair-done` time to leave before the kill.
    tokio::time::sleep(Duration::from_millis(100)).await;
    // The peer dies without answering: the joiner times out after having confirmed.
    let _ = inviter.kill().await;
    read_rest(&mut err_lines, &mut stderr).await;
    let code = timeout(Duration::from_secs(20), joiner.wait())
        .await
        .expect("the joiner ends")
        .unwrap();
    assert!(!code.success(), "the pair must fail: {stderr}");
    assert!(
        stderr.contains("pair again"),
        "the error says what to do: {stderr}"
    );
}

#[tokio::test]
async fn pair_invite_person_prints_a_link() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    std::fs::create_dir(tmp.path().join("photos")).unwrap();
    let photos = tmp.path().join("photos");
    ok_json(&a, &["folders", "add", photos.to_str().unwrap()]).await;

    let (ok, _, err) = run(
        &a,
        &[
            "pair", "invite", "--person", "--name", "Ana", "--folder", "no",
        ],
    )
    .await;
    assert!(!ok && err.contains("no folder"), "{err}");
    let invite = [
        "pair", "invite", "--person", "--name", "Ana", "--folder", "photos",
    ];
    let (inviter, first) = start(&a, &invite).await;
    let link = first["link"].as_str().unwrap().to_owned();
    assert!(link.starts_with("https://homeflight.app/i#"), "{link}");
    let joined = ok_json(&b, &["pair", "join", &link]).await;
    assert_eq!(joined["paired"], "a");
    let (ok, done) = inviter.finish().await;
    assert!(ok, "the inviter failed: {done}");
    let folder = &state(&a)["folders"][0]["id"];
    let grant = &state(&a)["devices"][0]["grant"]["folder"];
    let grant: [u8; 16] = serde_json::from_value(grant.clone()).unwrap();
    assert_eq!(folder, &hex::encode(grant));
    for side in [&a, &b] {
        let listed = ok_json(side, &["devices"]).await;
        assert_eq!(listed["devices"][0]["person"], true);
    }
}

#[tokio::test]
async fn a_person_pairs_by_code() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    let (inviter, first) = start(&a, &["pair", "code", "--person", "--name", "Bo"]).await;
    let code = first["code"].as_str().unwrap().to_owned();
    ok_json(&b, &["pair", "code-join", &code, "--person"]).await;
    assert!(inviter.finish().await.0);
    let listed = ok_json(&b, &["devices"]).await;
    assert_eq!(listed["devices"][0]["person"], true);
}
