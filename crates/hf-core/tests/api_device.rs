//! `Core` and this device: identity, name and relay.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::Path;
use std::sync::{Arc, Mutex};

use hf_core::api::{Core, Event, EventSink, NoSurface, Options, Platform, RelayConfig};
use hf_core::state::{FileStore, State, Store};
use hf_core::vault::FileVault;
use hf_proto::identity::card::SignedCard;
use tempfile::TempDir;

#[derive(Default)]
struct Events(Mutex<Vec<Event>>);

impl EventSink for Events {
    fn on_event(&self, event: Event) {
        self.0.lock().unwrap().push(event);
    }
}

fn options(home: &Path, events: Arc<Events>) -> Options {
    Options {
        home: home.to_owned(),
        platform: Platform::Linux,
        vault: Arc::new(FileVault::new(home.join("master.key"))),
        events,
        inbox: home.join("inbox"),
        surface: Arc::new(NoSurface),
    }
}

fn open(home: &Path) -> Core {
    Core::open(options(home, Arc::default())).unwrap()
}

fn state(home: &Path) -> State {
    let vault = Arc::new(FileVault::new(home.join("master.key")));
    FileStore::new(home.to_owned(), vault).load().unwrap()
}

fn seq(home: &Path) -> u64 {
    let card = hex::decode(state(home).card.unwrap()).unwrap();
    SignedCard::decode(&card).unwrap().unverified().seq
}

fn relay(url: &str) -> RelayConfig {
    RelayConfig {
        url: format!("{url}/"),
        dev: true,
        pin_cert: None,
        iroh_relay: None,
        iroh_pin_cert: None,
    }
}

#[test]
fn open_creates_an_identity_once() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let first = open(&home).device();
    assert_eq!(first.identity.len(), 16);
    assert_eq!(first.platform, 1);
    assert_eq!(first.relay_url, None);
    #[cfg(unix)] // Only Unix has 0700 mode bits; Windows inherits the profile's access list.
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&home).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }
    let seed = state(&home).identity;
    assert_eq!(open(&home).device().identity, first.identity);
    assert_eq!(state(&home).identity, seed);
}

#[test]
fn a_second_core_on_the_same_home_is_refused() {
    let tmp = TempDir::new().unwrap();
    let first = open(tmp.path());
    let clone = first.clone();
    drop(first);
    let second = Core::open(options(tmp.path(), Arc::default()));
    assert!(second.is_err(), "a clone still holds the home");
    drop(clone);
    open(tmp.path());
}

#[tokio::test(flavor = "multi_thread")]
async fn set_name_raises_the_card_seq() {
    let url = common::start_relay().await;
    let tmp = TempDir::new().unwrap();
    let events = Arc::new(Events::default());
    let core = Core::open(options(tmp.path(), Arc::clone(&events))).unwrap();
    core.set_relay(relay(&url)).await.unwrap();
    let before = seq(tmp.path());
    core.set_name("desk").await.unwrap();
    assert_eq!(seq(tmp.path()), before + 1);
    assert_eq!(core.device().name, "desk");
    assert!(core.set_name("").await.is_err());
    assert!(core.set_name(&"a".repeat(65)).await.is_err());
    assert_eq!(state(tmp.path()).name, "desk");
    assert_eq!(events.0.lock().unwrap().len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn set_relay_registers() {
    let url = common::start_relay().await;
    let tmp = TempDir::new().unwrap();
    let core = open(tmp.path());
    core.set_relay(relay(&url)).await.unwrap();
    assert_eq!(core.device().relay_url, Some(url.clone()));
    assert_eq!(state(tmp.path()).relay.unwrap().url, url);
    assert_eq!(seq(tmp.path()), 1);
    drop(core);
    assert_eq!(open(tmp.path()).device().relay_url, Some(url));
}

/// The limit is that of each step of the registration (`STEP` of `hf-transport-relay`).
#[tokio::test]
async fn a_relay_that_says_nothing_is_given_up_in_seconds_and_the_one_before_stays() {
    let url = common::start_relay().await;
    let tmp = TempDir::new().unwrap();
    let core = open(tmp.path());
    core.set_relay(relay(&url)).await.unwrap();
    // The system takes the connection, and nobody ever reads it.
    let mute = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let silent = relay(&format!("http://{}", mute.local_addr().unwrap()));
    tokio::time::pause();
    let start = tokio::time::Instant::now();
    let (set, named) = tokio::join!(core.set_relay(silent), core.set_name("desk"));
    assert!(set.unwrap_err().offline());
    named.unwrap();
    assert!(start.elapsed().as_secs() <= 16, "{:?}", start.elapsed());
    assert_eq!(core.device().relay_url, Some(url));
}
