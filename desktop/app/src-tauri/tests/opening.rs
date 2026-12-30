//! An engine that is closed: who waits for it, and when it is tried again.
#![allow(clippy::unwrap_used)]

mod common;

use std::fs;
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::device_at;
use homeflight_lib::opening::asks_nobody;
use tempfile::TempDir;

#[test]
fn an_engine_that_is_closed_is_tried_again_only_when_nobody_is_asked() {
    for code in ["noKeyring", "keyringLocked"] {
        assert!(asks_nobody(code, Some(false), false));
        assert!(!asks_nobody(code, Some(true), false));
        // It does not say: macOS asks each time, Windows never.
        assert!(!asks_nobody(code, None, false));
        assert!(asks_nobody(code, None, true));
    }
    assert!(asks_nobody("io", None, false));
    assert!(!asks_nobody("io", Some(true), false));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn a_command_that_waits_for_the_engine_holds_up_nobody_else() {
    let homes = TempDir::new().unwrap();
    let app = Arc::new(device_at(&homes, "a"));
    // The key is a directory: the engine tries for a second to open again.
    let key = homes.path().join("a/master.key");
    fs::rename(&key, homes.path().join("key")).unwrap();
    fs::create_dir(&key).unwrap();
    let other = homes.path().join("other");
    fs::create_dir(&other).unwrap();
    let changing = Arc::clone(&app);
    let changing = tokio::spawn(async move { changing.choose_inbox(Some(other)).await });
    // A slow disk takes its time to close the engine: until then it answers at once.
    let mut waits = false;
    for _ in 0..400 {
        let asking = Arc::clone(&app);
        let asking = tokio::spawn(async move { asking.device() });
        tokio::time::sleep(Duration::from_millis(25)).await;
        waits = !asking.is_finished();
        if waits || changing.is_finished() {
            break;
        }
    }
    assert!(waits, "it does not wait: nothing is tested");
    let since = Instant::now();
    tokio::spawn(async {}).await.unwrap();
    let held = since.elapsed();
    changing.abort();
    assert!(held < Duration::from_millis(200), "{held:?}");
}

/// It opens, but is not what this version reads: put aside, unless a newer version left it.
#[tokio::test(flavor = "multi_thread")]
async fn a_state_that_does_not_read_can_start_over_and_a_newer_one_cannot() {
    let homes = TempDir::new().unwrap();
    let home = homes.path().join("a");
    fs::create_dir(&home).unwrap();
    let state = home.join("state.json");
    let newer = r#"{"format":2,"name":5}"#;
    fs::write(&state, newer).unwrap();
    let app = device_at(&homes, "a");
    assert_eq!(app.device().unwrap_err().code, "newer");
    assert_eq!(app.start_over().await.unwrap_err().code, "usage");
    assert_eq!(fs::read_to_string(&state).unwrap(), newer);

    let other = r#"{"name":5}"#;
    fs::write(&state, other).unwrap();
    let app = device_at(&homes, "a");
    assert_eq!(app.device().unwrap_err().code, "json");
    app.start_over().await.unwrap();
    app.device().unwrap();
    let mut entries = fs::read_dir(&home).unwrap().flatten();
    let aside = entries.find(|e| e.file_name().to_string_lossy().starts_with("before-"));
    let aside = aside.unwrap().path().join("state.json");
    assert_eq!(fs::read_to_string(aside).unwrap(), other);
    app.close().await;
}
