//! The commands over an [`AppState`], without a window.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use hf_core::Error;
use hf_core::api::{Direction, Event, EventSink, NoSurface, Options, Phrase, Platform, Transfer};
use hf_core::vault::KeyVault;
use hf_delivery::{FailReason, SendState};
use homeflight_lib::commands::{PathInfo, inspect_paths};
use homeflight_lib::events::to_json;
use homeflight_lib::state::AppState;
use homeflight_lib::vault::NO_KEYRING;
use tempfile::TempDir;

struct TestVault(bool);

impl KeyVault for TestVault {
    fn master_key(&self) -> Result<[u8; 32], Error> {
        if self.0 {
            Ok([7; 32])
        } else {
            Err(Error::Usage(NO_KEYRING.into()))
        }
    }
}

struct Deaf;

impl EventSink for Deaf {
    fn on_event(&self, _event: Event) {}
}

fn app(home: &TempDir, keyring: bool) -> AppState {
    AppState::open(Options {
        home: home.path().join("home"),
        platform: Platform::Linux,
        vault: Arc::new(TestVault(keyring)),
        events: Arc::new(Deaf),
        inbox: home.path().join("inbox"),
        surface: Arc::new(NoSurface),
    })
}

#[tokio::test]
async fn set_name_then_device_returns_it() {
    let home = TempDir::new().unwrap();
    let app = app(&home, true);
    app.set_name("Study PC").await.unwrap();
    let device = app.device().unwrap();
    assert_eq!(device.name, "Study PC");
    let json = serde_json::to_value(device).unwrap();
    assert!(json["relayUrl"].is_null());
}

#[test]
fn events_are_camel_case_json() {
    let event = Event::Transfer(Transfer {
        id: "01".into(),
        direction: Direction::Sent,
        peer: "02".into(),
        peer_name: "Phone".into(),
        names: vec!["a.jpg".into()],
        bytes: 3,
        state: SendState::Failed(FailReason::NoSpace, 9),
        phrase: Phrase {
            key: "state.failed".into(),
            params: vec![("time".into(), "9".into())],
        },
        updated: 9,
        folder: None,
        path: None,
        note: None,
        action: None,
        can_retry: false,
        can_cancel: false,
    });
    let json = to_json(&event);
    assert_eq!(json["kind"], "transfer");
    assert_eq!(json["transfer"]["peerName"], "Phone");
    assert_eq!(json["transfer"]["direction"], "sent");
    assert_eq!(
        json["transfer"]["state"],
        serde_json::json!({ "kind": "failed", "reason": "noSpace", "time": 9 })
    );
    assert_eq!(json["transfer"]["phrase"]["params"][0][0], "time");
}

#[tokio::test]
async fn a_core_error_becomes_code_and_message() {
    let home = TempDir::new().unwrap();
    let error = app(&home, true).set_name("").await.unwrap_err();
    assert_eq!(error.code, "usage");
    assert_eq!(error.message, "the name must be 1 to 64 bytes");
}

#[test]
fn no_keyring_has_its_own_code() {
    let home = TempDir::new().unwrap();
    assert_eq!(app(&home, false).device().unwrap_err().code, "noKeyring");
}

#[tokio::test]
async fn inspect_paths_tells_files_folders_and_missing_ones() {
    let home = TempDir::new().unwrap();
    let file = home.path().join("a");
    std::fs::write(&file, b"abc").unwrap();
    let [file, folder, missing] = [file, home.path().to_owned(), home.path().join("no")]
        .map(|p| p.to_str().unwrap().to_owned());
    let info = |path: &String, bytes, is_dir, readable| PathInfo {
        path: path.clone(),
        bytes,
        is_dir,
        readable,
    };
    assert_eq!(
        inspect_paths(vec![file.clone(), folder.clone(), missing.clone()]).await,
        [
            info(&file, 3, false, true),
            info(&folder, 0, true, true),
            info(&missing, 0, false, false),
        ]
    );
}
