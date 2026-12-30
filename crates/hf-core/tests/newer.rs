//! What a newer version left is not touched, and what does not read loses nothing in silence.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use common::{options, paired_cores};
use hf_core::Error;
use hf_core::api::{Core, FileSource};
use serde_json::Value;

const AAD: &[u8] = b"homeflight state v1";
const FILES: [&str; 3] = ["state.sealed", "history.sealed", "history.sealed.copy"];

fn cipher(home: &Path) -> XChaCha20Poly1305 {
    let key: [u8; 32] = fs::read(home.join("master.key"))
        .unwrap()
        .try_into()
        .unwrap();
    XChaCha20Poly1305::new(&Key::from(key))
}

fn read(home: &Path, name: &str) -> Value {
    let sealed = fs::read(home.join(name)).unwrap();
    let (nonce, msg) = sealed.split_at(24);
    let nonce: [u8; 24] = nonce.try_into().unwrap();
    let plain = Payload { msg, aad: AAD };
    let plain = cipher(home).decrypt(&XNonce::from(nonce), plain).unwrap();
    serde_json::from_slice(&plain).unwrap()
}

fn write(home: &Path, name: &str, value: &Value) {
    let msg = serde_json::to_vec(value).unwrap();
    let nonce = [5; 24];
    let plain = Payload {
        msg: &msg,
        aad: AAD,
    };
    let body = cipher(home).encrypt(&XNonce::from(nonce), plain).unwrap();
    fs::write(home.join(name), [&nonce[..], &body].concat()).unwrap();
}

/// Every file of `home` but the lock.
fn whole(home: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut all = BTreeMap::new();
    let mut left = vec![home.to_owned()];
    while let Some(dir) = left.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                left.push(path);
            } else {
                all.insert(path.clone(), fs::read(path).unwrap());
            }
        }
    }
    all
}

fn refused(home: &Path) -> Error {
    Core::open(options(home).0).err().expect("it opened")
}

fn listed(home: &Path) -> Vec<String> {
    let core = Core::open(options(home).0).unwrap();
    core.transfers().into_iter().map(|t| t.id).collect()
}

/// The home of `a` with one send to `b` that waits, and its id.
async fn one_waits() -> (PathBuf, String, common::Relay, Core) {
    let (a, b, relay) = paired_cores().await;
    let file = relay.homes.path().join("one");
    fs::write(&file, "one").unwrap();
    a.start().await;
    let id = a.send_files("b", vec![FileSource::Path(file)]).await;
    a.stop().await;
    (relay.homes.path().join("a"), id.unwrap(), relay, b)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_home_of_a_newer_version_is_left_as_it_is() {
    let (home, id, _relay, _b) = one_waits().await;
    for name in FILES {
        let was = read(&home, name);
        assert_eq!(was["format"], 1, "{name}");
        let mut newer = was.clone();
        newer["format"] = 2.into();
        // Nothing else of it has to be what this version reads.
        newer["devices"] = "elsewhere".into();
        newer["records"] = "elsewhere".into();
        write(&home, name, &newer);
        let before = whole(&home);
        assert!(matches!(refused(&home), Error::Newer), "{name}");
        assert!(whole(&home) == before, "{name}: something was written");
        write(&home, name, &was);
    }
    assert_eq!(listed(&home), [id]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_home_from_before_the_number_is_read_and_numbered() {
    let (home, id, _relay, _b) = one_waits().await;
    let mut state = read(&home, "state.sealed");
    state.as_object_mut().unwrap().remove("format");
    write(&home, "state.sealed", &state);
    for name in ["history.sealed", "history.sealed.copy"] {
        let list = read(&home, name)["records"].clone();
        assert!(list.is_array());
        write(&home, name, &list);
    }
    let core = Core::open(options(&home).0).unwrap();
    assert_eq!(core.destinations().len(), 1);
    assert_eq!(core.transfers()[0].id, id);
    core.set_name("other").await.unwrap();
    core.cancel(&id).await.unwrap();
    drop(core);
    for name in FILES {
        assert_eq!(read(&home, name)["format"], 1, "{name}");
    }
}

/// Neither the list nor its copy opens: what waited is found by what was sealed of it, and still arrives.
#[tokio::test(flavor = "multi_thread")]
async fn a_send_that_waits_is_not_lost_with_the_list() {
    let (home, id, relay, b) = one_waits().await;
    for name in &FILES[1..] {
        fs::write(home.join(name), b"cut").unwrap();
    }
    let a = Core::open(options(&home).0).unwrap();
    let sent = a.transfers().remove(0);
    assert_eq!(
        (sent.id.as_str(), sent.names),
        (id.as_str(), vec!["one".to_owned()])
    );
    assert_eq!(
        (sent.peer_name.as_str(), sent.bytes, sent.can_cancel),
        ("b", 3, true)
    );
    assert_eq!(fs::read(home.join("history.sealed.bad")).unwrap(), b"cut");
    b.start().await;
    a.start().await;
    common::until(&a, &id, common::delivered).await;
    assert!(relay.homes.path().join("b/inbox/one").exists());
    a.stop().await;
    b.stop().await;
}

/// The disk does not say whether there is a state: no other one is written over it.
#[cfg(unix)]
#[test]
fn a_state_the_disk_does_not_show_is_not_replaced() {
    let home = tempfile::TempDir::new().unwrap();
    let state = home.path().join("state.sealed");
    // It leads to itself: the disk gives an error, and not that there is none.
    std::os::unix::fs::symlink(&state, &state).unwrap();
    assert!(matches!(refused(home.path()), Error::Io(_)));
    assert!(state.is_symlink(), "another identity was written over it");
}
