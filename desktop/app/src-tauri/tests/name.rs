//! The name a computer is born with.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use hf_core::api::{Event, EventSink, NoSurface, Options, Platform};
use hf_core::vault::FileVault;
use homeflight_lib::state::{AppState, computer_name};

struct Deaf;

impl EventSink for Deaf {
    fn on_event(&self, _: Event) {}
}

#[test]
fn a_host_name_becomes_a_device_name() {
    assert_eq!(computer_name(" studio.lan ").as_deref(), Some("studio"));
    assert_eq!(computer_name("PC-DE-ANA").as_deref(), Some("PC-DE-ANA"));
    assert_eq!(computer_name(&"ñ".repeat(40)), Some("ñ".repeat(32)));
    assert_eq!(
        computer_name(&format!("a{}", "ñ".repeat(40))).map(|n| n.len()),
        Some(63)
    );
    for says_nothing in ["", "  ", ".lan", "localhost", "localhost.localdomain"] {
        assert_eq!(computer_name(says_nothing), None, "{says_nothing:?}");
    }
}

#[tokio::test]
async fn a_new_device_takes_it_and_a_chosen_name_stays() {
    let home = tempfile::tempdir().unwrap();
    let app = AppState::open(Options {
        vault: Arc::new(FileVault::new(home.path().join("master.key"))),
        events: Arc::new(Deaf),
        inbox: home.path().join("inbox"),
        surface: Arc::new(NoSurface),
        platform: Platform::Linux,
        home: home.path().to_owned(),
    });
    let name = || app.core().unwrap().device().name;
    app.take_computer_name("studio.lan").await;
    assert_eq!(name(), "studio");
    app.set_name("Kitchen").await.unwrap();
    app.take_computer_name("studio.lan").await;
    assert_eq!(name(), "Kitchen");
}

/// `state::start` needs the running app, with the user's key, Downloads and relay: that it names the
/// computer, and before the page can ask for the name, is read in its source.
#[test]
fn the_start_of_the_app_takes_the_computers_name() {
    let source = include_str!("../src/state.rs").replace("\r\n", "\n");
    let body = |of: &str| {
        let from = source.split_once(of).unwrap().1;
        let code = from.split_once("\n}\n").unwrap().0.lines();
        let code = code.filter(|l| !l.trim_start().starts_with("//"));
        code.collect::<Vec<_>>().join("\n")
    };
    assert!(body("\npub fn start(").contains("block_on(begin(app))"));
    let begin = body("\npub(crate) async fn begin(");
    let named = begin.find("state.take_computer_name(&host");
    let managed = begin.find("spawn(").unwrap();
    assert!(
        named.is_some_and(|named| named < managed),
        "the start of the app does not name the computer before the page can ask"
    );
}
