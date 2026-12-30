//! What a received thing may do: the receiver's switches and `Event::Act`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use common::{Relay, Steps, options, paired_cores};
use hf_core::api::{
    Core, Direction, Event, FileSource, NoteInput, Settings, SurfaceState, Transfer,
};
use hf_core::state::{self, FileStore, PairKind, Store};
use hf_core::vault::FileVault;
use hf_delivery::{Act, Action};

const LINK: &str = "https://example.org/a";
const DAY_AGO: u64 = 25 * 3600;
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

/// A desktop in use, or with its session locked.
struct Desk {
    locked: bool,
}

impl SurfaceState for Desk {
    fn locked(&self) -> bool {
        self.locked
    }

    fn focused(&self) -> bool {
        true
    }

    fn phone(&self) -> bool {
        false
    }
}

/// The receiver `a` and the sender `b`.
struct Pair {
    a: Core,
    b: Core,
    events: Steps,
    relay: Relay,
}

/// Opens `home` again once the pairing task has let go of it.
async fn reopen(home: &Path, locked: bool) -> (Core, Steps) {
    for _ in 0..200 {
        let (mut opening, events) = options(home);
        opening.surface = Arc::new(Desk { locked });
        if let Ok(core) = Core::open(opening) {
            return (core, events);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the home stays locked");
}

/// Two paired homes, `a` with these switches and `b` paired to it since `paired`, both started.
async fn pair(settings: Settings, paired: impl Fn(u64) -> u64, locked: bool) -> Pair {
    let (a, b, relay) = paired_cores().await;
    let home = relay.homes.path().join("a");
    drop(a);
    let (a, events) = reopen(&home, locked).await;
    a.set_settings(settings).await.unwrap();
    let vault = Arc::new(FileVault::new(home.join("master.key")));
    let store = FileStore::new(home.clone(), vault);
    let mut state = store.load().unwrap();
    let at = state.devices[0].paired;
    assert!(state::now() - at < 600, "pairing dates the device: {at}");
    state.devices[0].paired = paired(at);
    store.save(&state).unwrap();
    a.start().await;
    b.start().await;
    Pair {
        a,
        b,
        events,
        relay,
    }
}

fn long_ago(at: u64) -> u64 {
    at - DAY_AGO
}

fn links_on() -> Settings {
    Settings {
        open_links: true,
        ..Settings::default()
    }
}

impl Pair {
    /// The next thing `a` received, and the action its `Act` event carries, if one follows.
    async fn next(&mut self) -> (Transfer, Option<Action>) {
        let got = self.events.transfer().await;
        assert_eq!(got.direction, Direction::Received);
        let action = got.action.unwrap();
        if action == Action::Show {
            tokio::time::sleep(Duration::from_millis(200)).await;
            let mut rest = self.events.waiting().into_iter();
            assert!(!rest.any(|e| matches!(e, Event::Act { .. })));
            return (got, None);
        }
        let Event::Act { id, action } = self.events.event().await else {
            panic!("no act after the transfer");
        };
        assert_eq!(id, got.id);
        assert_eq!(got.action, Some(action));
        (got, Some(action))
    }

    async fn link(&mut self) -> Option<Action> {
        let note = NoteInput::Link(LINK.into());
        self.b.send_note("a", note).await.unwrap();
        self.next().await.1
    }

    async fn files(&mut self, files: &[(&str, &[u8])]) -> Option<Action> {
        let dir = tempfile::TempDir::new().unwrap();
        let sources = files.iter().map(|(name, bytes)| {
            let path = dir.path().join(name);
            fs::write(&path, bytes).unwrap();
            FileSource::Path(path)
        });
        self.b.send_files("a", sources.collect()).await.unwrap();
        self.next().await.1
    }

    async fn stop(self) {
        self.a.stop().await;
        self.b.stop().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn with_everything_off_a_link_only_gets_a_button() {
    let mut two = pair(Settings::default(), long_ago, false).await;
    assert_eq!(two.link().await, Some(Action::Button(Act::OpenLink)));
    let home = two.relay.homes.path().join("a");
    let Pair { a, b, .. } = two;
    a.stop().await;
    b.stop().await;
    drop(a);
    // The list keeps what may be offered.
    let (a, _events) = reopen(&home, false).await;
    let kept = a.transfers().remove(0).action;
    assert_eq!(kept, Some(Action::Button(Act::OpenLink)));
}

#[tokio::test(flavor = "multi_thread")]
async fn open_links_on_opens_a_link_from_an_own_device() {
    let mut two = pair(links_on(), long_ago, false).await;
    assert_eq!(two.link().await, Some(Action::Auto(Act::OpenLink)));
    // What was sent offers nothing.
    let sent = two.b.transfers().remove(0);
    assert_eq!(sent.action, None);
    two.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_paired_before_this_card_is_not_trusted() {
    let mut two = pair(links_on(), |_| 0, false).await;
    assert_eq!(two.link().await, Some(Action::Button(Act::OpenLink)));
    two.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_just_paired_is_not_trusted() {
    let mut two = pair(links_on(), |at| at, false).await;
    assert_eq!(two.link().await, Some(Action::Button(Act::OpenLink)));
    two.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fourth_action_in_a_minute_is_not_automatic() {
    let mut two = pair(links_on(), long_ago, false).await;
    for _ in 0..3 {
        assert_eq!(two.link().await, Some(Action::Auto(Act::OpenLink)));
    }
    assert_eq!(two.link().await, Some(Action::Button(Act::OpenLink)));
    two.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_never_opens_by_itself_when_open_files_is_off() {
    let mut two = pair(links_on(), long_ago, false).await;
    let image = two.files(&[("a.png", PNG)]).await;
    assert_eq!(image, Some(Action::Button(Act::OpenFile)));
    // The bytes say what it is, whatever its name says.
    assert_eq!(
        two.files(&[("b.png", b"\x7fELF\x02\x01\x01\0")]).await,
        None
    );
    assert_eq!(two.files(&[("c.png", PNG), ("d.png", PNG)]).await, None);
    two.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn open_files_on_opens_an_image() {
    let settings = Settings {
        open_files: true,
        ..Settings::default()
    };
    let mut two = pair(settings, long_ago, false).await;
    let image = two.files(&[("a.png", PNG)]).await;
    assert_eq!(image, Some(Action::Auto(Act::OpenFile)));
    two.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_locked_session_gets_a_button() {
    let mut two = pair(links_on(), long_ago, true).await;
    assert_eq!(two.link().await, Some(Action::Button(Act::OpenLink)));
    two.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_from_a_person_acts_by_itself() {
    let all_on = Settings {
        open_links: true,
        copy_texts: true,
        open_files: true,
        ..Settings::default()
    };
    let mut two = pair(all_on, long_ago, false).await;
    // Accepted too: a round that opens after this edit would hold the first thing of a person until it is.
    let edit = two.a.edit_state(|state| {
        let device = state.devices.iter_mut().find(|d| d.name == "b").unwrap();
        device.kind = PairKind::Person;
        device.accepted = true;
    });
    edit.await.unwrap();
    assert_eq!(two.link().await, Some(Action::Button(Act::OpenLink)));
    let image = two.files(&[("a.png", PNG)]).await;
    assert_eq!(image, Some(Action::Button(Act::OpenFile)));
    let note = NoteInput::Text("hello".into());
    two.b.send_note("a", note).await.unwrap();
    assert_eq!(two.next().await.1, Some(Action::Button(Act::Copy)));
    two.stop().await;
}
