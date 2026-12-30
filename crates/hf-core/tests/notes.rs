//! `Core::send_note`: a link or a text to a paired device.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use common::{
    CHILD, Relay, WAITING, delivered, options, paired_cores, run_child, send, spools, state_of,
    until,
};
use hf_core::Error;
use hf_core::api::{Core, Direction, Event, NoteInput, Settings, Transfer};
use hf_core::state::{self, FileStore, Store};
use hf_core::vault::FileVault;
use hf_delivery::{Block, SendState};
use hf_proto::identity::card::SignedCard;

/// The note `core` received, once it is there.
async fn received(core: &Core) -> Transfer {
    let waited = async {
        loop {
            let mut got = core.transfers().into_iter();
            if let Some(got) = got.find(|t| t.direction == Direction::Received) {
                return got;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let waited = tokio::time::timeout(Duration::from_mins(1), waited).await;
    waited.expect("a note within 60 s")
}

async fn both_started() -> (Core, Core, Relay) {
    let (a, b, relay) = paired_cores().await;
    a.start().await;
    b.start().await;
    (a, b, relay)
}

fn store(home: &Path) -> FileStore {
    let vault = Arc::new(FileVault::new(home.join("master.key")));
    FileStore::new(home.to_owned(), vault)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_arrives_in_the_history() {
    let (a, b, _relay) = both_started().await;
    let url = "https://example.org/a?b=1";
    let id = a.send_note("b", NoteInput::Link(url.into())).await.unwrap();
    let got = received(&b).await;
    assert_eq!(got.id, id);
    let note = got.note.unwrap();
    assert_eq!(note.link_host.as_deref(), Some("example.org"));
    assert_eq!(b.note_link(&id).as_deref(), Some(url));
    until(&a, &id, delivered).await;
    let sent = a.transfers().remove(0);
    let note = sent.note.unwrap();
    assert_eq!(note.link_host.as_deref(), Some("example.org"));
    assert!(sent.names.is_empty());
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_text_arrives_cleaned() {
    let (a, b, _relay) = both_started().await;
    let text = NoteInput::Text("hel\u{200B}lo".into());
    let id = a.send_note("b", text).await.unwrap();
    let got = received(&b).await;
    assert_eq!(got.note.unwrap().text.as_deref(), Some("hello"));
    until(&a, &id, delivered).await;
    let sent = a.transfers().remove(0);
    assert_eq!(sent.note.unwrap().text.as_deref(), Some("hello"));
    assert_eq!(sent.bytes, 5);
    a.stop().await;
    b.stop().await;
}

/// What the user turns off is gone at once: the list has the text itself, on the screens, on the disk and after
/// a restart, also when it is turned on again.
#[tokio::test(flavor = "multi_thread")]
async fn turning_the_history_off_takes_the_notes_received_too_and_tells_it() {
    let (a, b, mut relay) = both_started().await;
    let text = NoteInput::Text("hello".into());
    let id = a.send_note("b", text).await.unwrap();
    until(&a, &id, delivered).await;
    received(&b).await;
    let on = b.settings();
    let off = Settings {
        keep_history: false,
        ..on
    };
    b.set_settings(off).await.unwrap();
    assert_eq!(b.transfers(), []);
    while relay.b_events.event().await != Event::History {}
    b.set_settings(on).await.unwrap();
    assert_eq!(b.transfers(), []);
    a.stop().await;
    b.stop().await;
    drop(b);
    let b = Core::open(options(&relay.homes.path().join("b")).0).unwrap();
    assert_eq!(b.transfers(), []);
}

/// With "keep history" off a note that arrived stays a day; a file that arrived does not.
#[tokio::test(flavor = "multi_thread")]
async fn a_received_note_stays_a_day_without_history() {
    if let Some(home) = std::env::var_os(CHILD) {
        let core = Core::open(options(home.as_ref()).0).unwrap();
        assert_eq!(core.transfers(), []);
        return;
    }
    let (a, b, relay) = both_started().await;
    let off = Settings {
        keep_history: false,
        ..Settings::default()
    };
    b.set_settings(off).await.unwrap();
    let (file, _) = send(&relay, &a, "a.bin").await;
    until(&a, &file, delivered).await;
    let url = "https://example.org/a";
    let link = a.send_note("b", NoteInput::Link(url.into())).await.unwrap();
    until(&a, &link, delivered).await;
    let text = NoteInput::Text("hello".into());
    let text = a.send_note("b", text).await.unwrap();
    until(&a, &text, delivered).await;
    let mut listed: Vec<String> = b.transfers().into_iter().map(|t| t.id).collect();
    listed.sort();
    let mut notes = [link.clone(), text];
    notes.sort();
    assert_eq!(listed, notes);
    assert_eq!(b.note_link(&link).as_deref(), Some(url));
    a.stop().await;
    b.stop().await;
    drop(b);
    let home = relay.homes.path().join("b");
    let later = (24 * 3600 + 60).to_string();
    let envs = [
        (CHILD, home.to_str().unwrap()),
        ("HF_CLI_TEST_NOW_OFFSET", later.as_str()),
    ];
    run_child("a_received_note_stays_a_day_without_history", &envs);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_javascript_link_is_refused_by_the_sender() {
    let (a, _b, relay) = paired_cores().await;
    a.start().await;
    let long = "x".repeat(65537);
    let refused = [
        NoteInput::Link("javascript:alert(1)".into()),
        NoteInput::Link("not a url".into()),
        NoteInput::Text("\u{200B}".into()),
        NoteInput::Text(long),
    ];
    for note in refused {
        let sent = a.send_note("b", note).await;
        let Err(Error::Usage(said)) = sent else {
            panic!("{sent:?}");
        };
        assert!(!said.contains("alert"), "{said}");
    }
    assert!(a.transfers().is_empty());
    a.stop().await;
    drop(relay);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_note_to_an_off_peer_waits_and_arrives_when_it_starts() {
    let (a, b, _relay) = paired_cores().await;
    a.start().await;
    let text = NoteInput::Text("later".into());
    let id = a.send_note("b", text).await.unwrap();
    until(&a, &id, |s| *s == WAITING).await;
    b.start().await;
    let got = received(&b).await;
    assert_eq!(got.note.unwrap().text.as_deref(), Some("later"));
    until(&a, &id, delivered).await;
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_note_to_a_peer_without_feature_3_is_refused() {
    let (a, _b, relay) = paired_cores().await;
    let b_state = store(&relay.homes.path().join("b")).load().unwrap();
    let a_store = store(&relay.homes.path().join("a"));
    let mut a_state = a_store.load().unwrap();
    let stored = hex::decode(&a_state.devices[0].card).unwrap();
    let mut card = SignedCard::decode(&stored).unwrap().unverified().clone();
    card.features.retain(|f| *f != 3);
    let key = state::identity_key(&b_state).unwrap();
    a_state.devices[0].card = hex::encode(key.sign(card).encode());
    a_store.save(&a_state).unwrap();
    a.start().await;
    let sent = a.send_note("b", NoteInput::Text("hello".into())).await;
    let refused = matches!(sent, Err(Error::Blocked(Block::UpdateNeeded)));
    assert!(refused, "{sent:?}");
    assert!(a.transfers().is_empty());
    assert!(!relay.homes.path().join("a/outgoing").exists());
    a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_expired_note_is_sent_again() {
    if let Some(home) = std::env::var_os(CHILD) {
        let home = PathBuf::from(home);
        let core = Core::open(options(&home).0).unwrap();
        let id = core.transfers().remove(0).id;
        core.start().await;
        until(&core, &id, |s| matches!(s, SendState::Expired(_))).await;
        // The queue may still hold the one it has just let expire.
        let new = loop {
            match core.retry(&id).await {
                Err(Error::Usage(said)) if said.contains("already") => {
                    tokio::task::yield_now().await;
                }
                made => break made.unwrap(),
            }
        };
        assert_ne!(new, id);
        let listed = core.transfers();
        assert_eq!(listed.len(), 1);
        let note = listed[0].note.clone().unwrap();
        assert_eq!(note.text.as_deref(), Some("again"));
        assert!(!matches!(state_of(&core, &new), SendState::Failed(..)));
        assert_eq!(spools(&home), 1);
        core.stop().await;
        return;
    }
    let (a, _b, relay) = paired_cores().await;
    a.start().await;
    let text = NoteInput::Text("again".into());
    let id = a.send_note("b", text).await.unwrap();
    until(&a, &id, |s| *s == WAITING).await;
    a.stop().await;
    drop(a);
    let home = relay.homes.path().join("a");
    // The envelope lasts 7 days, not more.
    let later = (7 * 24 * 3600 + 60).to_string();
    let envs = [
        (CHILD, home.to_str().unwrap()),
        ("HF_CLI_TEST_NOW_OFFSET", later.as_str()),
    ];
    run_child("an_expired_note_is_sent_again", &envs);
}
