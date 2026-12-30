//! `FileStore` seals the state with the key of its `FileVault` and migrates an old plain file.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;
use std::sync::Arc;

use hf_core::state::{FileStore, State, Store};
use hf_core::vault::FileVault;
use tempfile::TempDir;

fn store(dir: &Path) -> FileStore {
    FileStore::new(
        dir.to_owned(),
        Arc::new(FileVault::new(dir.join("master.key"))),
    )
}

fn sample() -> State {
    State {
        name: "yo".into(),
        identity: "11".repeat(32),
        mailbox: "22".repeat(32),
        node: "33".repeat(32),
        ..State::default()
    }
}

fn json(state: &State) -> serde_json::Value {
    serde_json::to_value(state).unwrap()
}

#[test]
fn state_round_trips_sealed() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().join("home");
    let store = store(&dir);
    let state = sample();
    store.save(&state).unwrap();
    assert!(dir.join("state.sealed").exists());
    assert!(!dir.join("state.json").exists());
    let loaded = store.load().unwrap();
    assert_eq!(json(&loaded), json(&state));
}

#[test]
fn a_changed_byte_is_refused() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().join("home");
    let store = store(&dir);
    store.save(&sample()).unwrap();
    let path = dir.join("state.sealed");
    let mut bytes = std::fs::read(&path).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    std::fs::write(&path, bytes).unwrap();
    assert!(store.load().is_err());
}

#[test]
fn the_wrong_key_is_refused() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().join("home");
    store(&dir).save(&sample()).unwrap();
    let other = FileVault::new(tmp.path().join("other.key"));
    let wrong = FileStore::new(dir, Arc::new(other));
    assert!(wrong.load().is_err());
}

#[test]
fn a_plain_state_is_migrated_once() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().join("home");
    std::fs::create_dir_all(&dir).unwrap();
    let state = sample();
    std::fs::write(
        dir.join("state.json"),
        serde_json::to_vec_pretty(&state).unwrap(),
    )
    .unwrap();

    let store = store(&dir);
    let loaded = store.load().unwrap();
    assert_eq!(json(&loaded), json(&state));
    assert!(dir.join("state.sealed").exists());
    assert!(!dir.join("state.json").exists());

    let mut changed = sample();
    changed.name = "other".into();
    std::fs::write(
        dir.join("state.json"),
        serde_json::to_vec_pretty(&changed).unwrap(),
    )
    .unwrap();
    assert_eq!(json(&store.load().unwrap()), json(&state));
}

#[test]
fn the_sealed_file_has_no_seed_in_clear() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().join("home");
    let state = sample();
    store(&dir).save(&state).unwrap();
    let bytes = std::fs::read(dir.join("state.sealed")).unwrap();
    let seed = state.identity.as_bytes();
    assert!(
        !bytes.windows(seed.len()).any(|w| w == seed),
        "the identity hex must not be in the sealed file"
    );
    let raw = hex::decode(&state.identity).unwrap();
    assert!(!bytes.windows(raw.len()).any(|w| w == raw));
}

#[test]
fn saves_at_the_same_time_leave_one_that_opens() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().join("home");
    let store = store(&dir);
    store.save(&sample()).unwrap();
    std::thread::scope(|scope| {
        for n in 0..8 {
            let store = &store;
            scope.spawn(move || {
                let mut state = sample();
                // Of other lengths, so that a mix of two does not open.
                state.name = "x".repeat(n * 5000);
                for _ in 0..20 {
                    store.save(&state).unwrap();
                    assert_eq!(store.load().unwrap().identity, state.identity);
                }
            });
        }
    });
    let left = std::fs::read_dir(&dir).unwrap();
    let left = left.filter(|f| f.as_ref().unwrap().path().extension() == Some("tmp".as_ref()));
    assert_eq!(left.count(), 0);
}

/// A cut at the very first start, between making the file and writing it.
#[test]
fn an_empty_key_is_made_again_only_when_nothing_needs_it() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().join("home");
    std::fs::create_dir(&dir).unwrap();
    let key = dir.join("master.key");
    std::fs::write(&key, b"").unwrap();
    store(&dir).save(&sample()).unwrap();
    assert_eq!(std::fs::read(&key).unwrap().len(), 32);
    assert_eq!(json(&store(&dir).load().unwrap()), json(&sample()));

    // Now there is a state: no new key goes over it.
    let sealed = std::fs::read(dir.join("state.sealed")).unwrap();
    for broken in [&b""[..], b"short"] {
        std::fs::write(&key, broken).unwrap();
        assert!(store(&dir).load().is_err());
        let error = store(&dir).save(&sample()).unwrap_err().to_string();
        assert!(error.contains("invalid master key"), "{error}");
        assert_eq!(std::fs::read(&key).unwrap(), broken);
        assert_eq!(std::fs::read(dir.join("state.sealed")).unwrap(), sealed);
    }
    // The list alone needs it too, and one cut short is no trace of a first start.
    std::fs::remove_file(dir.join("state.sealed")).unwrap();
    assert!(store(&dir).save(&sample()).is_err());
    std::fs::write(&key, b"").unwrap();
    std::fs::write(dir.join("history.sealed"), b"list").unwrap();
    assert!(store(&dir).save(&sample()).is_err());
}
