//! Files from one home to another: the bytes match and each file arrives under its name, with
//! nothing of the partial left behind.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::{Path, PathBuf};

use common::{dirs, home, ok_json, run, start, start_relay};
use serde_json::Value;

/// A 5 MiB file of bytes that are not all the same, so a bad copy is not the same file.
fn pattern(size: usize) -> Vec<u8> {
    (0..size)
        .map(|i| u8::try_from((i * 7 + i / 251) & 0xff).unwrap_or(0))
        .collect()
}

/// Pairs `a` with `b` by link, with `--yes` answering the confirmation.
async fn pair(a: &Path, b: &Path) {
    let (inviter, first) = start(a, &["pair", "invite"]).await;
    let link = first["link"].as_str().unwrap().to_owned();
    let joined = ok_json(b, &["pair", "join", &link]).await;
    assert_eq!(joined["paired"], "a");
    let (ok, done) = inviter.finish().await;
    assert!(ok, "the inviter failed: {done}");
}

#[tokio::test(flavor = "multi_thread")]
async fn one_file_goes_direct_to_a_paired_home() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    pair(&a, &b).await;

    let data = pattern(5 * 1024 * 1024);
    let file = tmp.path().join("photo.bin");
    std::fs::write(&file, &data).unwrap();
    let dir = tmp.path().join("received");

    let (receiver, first) = start(&b, &["receive", "--dir", dir.to_str().unwrap(), "--once"]).await;
    assert_eq!(first["receiving"], true, "{first}");

    let sent = ok_json(
        &a,
        &[
            "send",
            file.to_str().unwrap(),
            "--to",
            "b",
            "--via",
            "direct",
        ],
    )
    .await;
    assert_eq!(sent["path"], "direct", "{sent}");
    assert_eq!(sent["bytes"], 5 * 1024 * 1024);
    assert_eq!(sent["confirmed"], true, "{sent}");

    let (ok, done) = receiver.finish().await;
    assert!(ok, "the receiver failed: {done}");
    assert_eq!(done["received"], serde_json::json!(["photo.bin"]));
    assert_eq!(std::fs::read(dir.join("photo.bin")).unwrap(), data);
    let leftovers: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| n.ends_with(".partial"))
        .collect();
    assert!(leftovers.is_empty(), "partial files left: {leftovers:?}");
}

/// Sends `files` from a fresh home `a` to `b` over the pipe; returns what `send` and `receive` said
/// and the folder the files arrived in.
async fn over_the_pipe(tmp: &Path, files: &[PathBuf]) -> (Value, Value, PathBuf) {
    let relay = start_relay().await;
    let a = home(tmp, "a", &relay).await;
    let b = home(tmp, "b", &relay).await;
    pair(&a, &b).await;
    let dir = tmp.join("received");
    let (receiver, first) = start(&b, &["receive", "--dir", dir.to_str().unwrap(), "--once"]).await;
    assert_eq!(first["receiving"], true, "{first}");
    let mut args = vec!["send"];
    args.extend(files.iter().map(|f| f.to_str().unwrap()));
    args.extend(["--to", "b", "--via", "relay"]);
    let sent = ok_json(&a, &args).await;
    let (ok, done) = receiver.finish().await;
    assert!(ok, "the receiver failed: {done}");
    (sent, done, dir)
}

/// Writes `data` to `tmp/<name>`, making the folders in between.
fn file(tmp: &Path, name: &str, data: &[u8]) -> PathBuf {
    let path = tmp.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, data).unwrap();
    path
}

#[tokio::test(flavor = "multi_thread")]
async fn three_files_arrive_as_three_files() {
    let tmp = dirs();
    let inputs = [
        ("empty", Vec::new()),
        ("one", vec![9]),
        ("big", pattern(17 * 1024 * 1024)),
    ];
    let files: Vec<_> = inputs.iter().map(|(n, d)| file(tmp.path(), n, d)).collect();
    let (sent, done, dir) = over_the_pipe(tmp.path(), &files).await;
    assert_eq!(sent["files"], 3, "{sent}");
    assert_eq!(sent["bytes"], 17 * 1024 * 1024 + 1);
    assert_eq!(done["received"], serde_json::json!(["empty", "one", "big"]));
    for (name, data) in inputs {
        assert_eq!(std::fs::read(dir.join(name)).unwrap(), data, "{name}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn two_files_with_the_same_name_both_arrive() {
    let tmp = dirs();
    let files = [
        file(tmp.path(), "x/a.txt", b"first"),
        file(tmp.path(), "y/a.txt", b"second"),
    ];
    let (_, done, dir) = over_the_pipe(tmp.path(), &files).await;
    assert_eq!(done["received"], serde_json::json!(["a.txt", "a (2).txt"]));
    assert_eq!(std::fs::read(dir.join("a.txt")).unwrap(), b"first");
    assert_eq!(std::fs::read(dir.join("a (2).txt")).unwrap(), b"second");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_directory_is_refused() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    pair(&a, &b).await;
    let folder = tmp.path().to_str().unwrap();
    let (ok, _, err) = run(&a, &["send", folder, "--to", "b"]).await;
    assert!(!ok);
    assert!(err.contains("folders are not sent"), "{err}");
}
