//! `receive` never replaces an existing file (`a.txt`, `a (2).txt`) and never touches a user's own
//! `.a.txt.partial`; partial files live only in the private `.homeflight-partial/` folder.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::Path;

use common::{dirs, home, ok_json, start, start_relay};

/// Pairs `a` with `b` by link, with `--yes` answering the confirmation.
async fn pair(a: &Path, b: &Path) {
    let (inviter, first) = start(a, &["pair", "invite"]).await;
    let link = first["link"].as_str().unwrap().to_owned();
    let joined = ok_json(b, &["pair", "join", &link]).await;
    assert_eq!(joined["paired"], "a");
    let (ok, done) = inviter.finish().await;
    assert!(ok, "the inviter failed: {done}");
}

/// Sends the file `src` from `a` to `b`, receiving once into `dir`; returns the names `b` reports.
async fn send_once(a: &Path, b: &Path, src: &Path, dir: &Path) -> Vec<String> {
    let (receiver, first) = start(b, &["receive", "--dir", dir.to_str().unwrap(), "--once"]).await;
    assert_eq!(first["receiving"], true, "{first}");
    let sent = ok_json(
        a,
        &[
            "send",
            src.to_str().unwrap(),
            "--to",
            "b",
            "--via",
            "direct",
        ],
    )
    .await;
    assert_eq!(sent["path"], "direct", "{sent}");
    let (ok, done) = receiver.finish().await;
    assert!(ok, "the receiver failed: {done}");
    done["received"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n.as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dot_file_arrives_under_a_visible_name() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    pair(&a, &b).await;

    let dir = tmp.path().join("received");
    std::fs::create_dir(&dir).unwrap();
    let mut receiver = common::receiver::start_receiver(&b, &dir, false).await;
    let (transport, to) = common::receiver::client(&a, &b).await;

    let (tid, head, chunks) = common::receiver::sealed(&a, ".bashrc", b"shell");
    common::receiver::push(&transport, &to, tid, 0, &head).await;
    for (n, bytes) in &chunks {
        common::receiver::push(&transport, &to, tid, *n, bytes).await;
    }

    let done = receiver.next_json().await;
    transport.close().await;
    assert_eq!(done["received"], serde_json::json!(["_.bashrc"]));
    assert!(!dir.join(".bashrc").exists());
    assert_eq!(std::fs::read(dir.join("_.bashrc")).unwrap(), b"shell");
}

#[tokio::test(flavor = "multi_thread")]
async fn receive_never_overwrites_and_keeps_partials_private() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    pair(&a, &b).await;

    let dir = tmp.path().join("received");
    std::fs::create_dir(&dir).unwrap();
    let own_partial = dir.join(".a.txt.partial");
    std::fs::write(&own_partial, b"mio").unwrap();

    let first_src = tmp.path().join("first").join("a.txt");
    std::fs::create_dir_all(first_src.parent().unwrap()).unwrap();
    std::fs::write(&first_src, b"one").unwrap();
    let second_src = tmp.path().join("second").join("a.txt");
    std::fs::create_dir_all(second_src.parent().unwrap()).unwrap();
    std::fs::write(&second_src, b"two").unwrap();

    assert_eq!(send_once(&a, &b, &first_src, &dir).await, ["a.txt"]);
    assert_eq!(send_once(&a, &b, &second_src, &dir).await, ["a (2).txt"]);

    assert_eq!(std::fs::read(dir.join("a.txt")).unwrap(), b"one");
    assert_eq!(std::fs::read(dir.join("a (2).txt")).unwrap(), b"two");
    assert_eq!(std::fs::read(&own_partial).unwrap(), b"mio");

    let mut entries: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .collect();
    entries.sort();
    assert_eq!(entries, [".a.txt.partial", "a (2).txt", "a.txt"]);
}
