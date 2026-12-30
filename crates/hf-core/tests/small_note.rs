//! A notification extension takes a link or a text while the app is not running.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[allow(dead_code)]
#[path = "guardian_send/fake.rs"]
mod fake;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use hf_core::api::{Core, Event, PushShown, Settings, SmallResult, receive_small};
use hf_core::control::{self, Reply};
use hf_core::peer;
use hf_core::state::{self, PairKind, Store};
use hf_core::vault::FileVault;
use hf_crypto::envelope::{Seal, TagKey, seal_control, seal_note};
use hf_delivery::{Act, Action};
use hf_proto::common::{Ext, Id16};
use hf_proto::control::WakeNotice;
use hf_proto::envelope::note::Note;

use common::people::store;
use common::{CHILD, Relay, options, paired_cores, pipe_only, run_child};
use fake::{Fake, eventually};

const LINK: &str = "https://example.org/a?secret=1";

/// Each test runs in a process of its own, with no local network.
fn in_child(name: &str) -> bool {
    if std::env::var_os(CHILD).is_some() {
        return true;
    }
    run_child(name, &[(CHILD, "1"), ("HF_TEST_NO_LAN", "1")]);
    false
}

/// A note of `a`, whose mailbox is played by hand, to `b`, whose app is gone.
struct Sent {
    relay: Relay,
    transfer: Id16,
    head: Vec<u8>,
    a: Fake,
}

fn link() -> Note {
    Note::Link {
        url: LINK.into(),
        title: None,
        ext: Ext::default(),
    }
}

async fn sent(note: Note) -> Sent {
    let (a, b, relay) = paired_cores().await;
    pipe_only(&a, &relay.server.url).await;
    pipe_only(&b, &relay.server.url).await;
    drop((a, b));
    let (state, inbox) = common::fake_receiver(&relay.homes.path().join("a")).await;
    let a = Fake { state, inbox };
    let sealed = with_seal(&a, |seal| seal_note(seal, note).unwrap());
    Sent {
        transfer: sealed.manifest.unverified().transfer_id,
        head: sealed.head,
        relay,
        a,
    }
}

fn with_seal<T>(a: &Fake, make: impl FnOnce(&Seal<'_>) -> T) -> T {
    let now = state::now();
    let peer = peer::find(&a.state, "b", now).unwrap();
    let key = state::identity_key(&a.state).unwrap();
    make(&Seal {
        key: &key,
        to: &peer.prekey,
        tag_key: TagKey::Token(peer.token),
        created: now,
        expires: now + 3600,
    })
}

impl Sent {
    fn home(&self) -> PathBuf {
        self.relay.homes.path().join("b")
    }

    fn extension(&self, seconds: u32) -> tokio::task::JoinHandle<SmallResult> {
        let notice = WakeNotice {
            transfer: self.transfer,
            files: 0,
            bytes: 30,
            fetch: 2,
            media_type: None,
            sender: None,
            ext: Ext::default(),
        };
        let payload = with_seal(&self.a, |seal| {
            seal_control(seal, notice.encode()).unwrap().head
        });
        let home = self.home();
        let vault = Arc::new(FileVault::new(home.join("master.key")));
        let inbox = home.join("inbox");
        tokio::spawn(receive_small(
            home,
            inbox,
            vault,
            payload,
            seconds,
            20 << 20,
        ))
    }

    async fn put(&self) {
        self.a.put("b", self.transfer, 0, &self.head).await;
    }

    async fn taken(&mut self) -> SmallResult {
        let extension = self.extension(25);
        self.put().await;
        let (_, _, bytes) = self.a.next().await;
        let answer = control::open(&self.a.state, &bytes, state::now()).unwrap();
        assert!(matches!(answer.1, Reply::Ack { .. }));
        extension.await.unwrap()
    }

    fn change(&self, change: impl FnOnce(&mut state::State)) {
        let mut kept = store(&self.home()).load().unwrap();
        change(&mut kept);
        store(&self.home()).save(&kept).unwrap();
    }
}

/// Whether a file under `dir` has `words` in the clear.
fn says(dir: &Path, words: &str) -> bool {
    fs::read_dir(dir).unwrap().flatten().any(|entry| {
        let path = entry.path();
        if path.is_dir() {
            return says(&path, words);
        }
        let bytes = fs::read(path).unwrap_or_default();
        bytes.windows(words.len()).any(|w| w == words.as_bytes())
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_is_taken_and_the_app_lists_it_without_opening_it() {
    if !in_child("a_link_is_taken_and_the_app_lists_it_without_opening_it") {
        return;
    }
    let mut sent = sent(link()).await;
    // Links of own devices open by themselves here, and `a` has been one for long.
    sent.change(|state| {
        state.settings = Settings {
            open_links: true,
            ..state.settings
        };
        state.devices[0].paired = state::now() - 7 * 24 * 3600;
    });
    let before = fs::read(sent.home().join("state.sealed")).unwrap();
    let result = sent.taken().await;
    let id = hex::encode(sent.transfer);
    assert_eq!(result.id.as_ref(), Some(&id));
    assert!(result.stored.is_empty());
    let note = result.note.unwrap();
    assert_eq!(note.link_host.as_deref(), Some("example.org"));
    let PushShown::Notice { from, count, .. } = result.shown else {
        panic!("not a notice");
    };
    assert_eq!((from.as_str(), count), ("a", 0));
    // It wrote neither the state nor the history, and the link is nowhere in the clear.
    let after = fs::read(sent.home().join("state.sealed")).unwrap();
    assert!(before == after && !sent.home().join("history.sealed").exists());
    assert!(!says(&sent.home(), "example.org"));

    let (options, mut events) = options(&sent.home());
    let core = Core::open(options).unwrap();
    core.start().await;
    eventually(|| !core.transfers().is_empty()).await;
    let listed = core.transfers().remove(0);
    assert_eq!((&listed.id, listed.peer_name.as_str()), (&id, "a"));
    assert_eq!(listed.action, Some(Action::Button(Act::OpenLink)));
    assert_eq!(core.note_link(&id).as_deref(), Some(LINK));
    eventually(|| fs::read_dir(sent.home().join("small")).unwrap().count() == 0).await;
    // Nobody is told to do anything: its notice was shown already.
    while let Ok(event) = tokio::time::timeout(Duration::from_secs(1), events.event()).await {
        assert!(!matches!(event, Event::Act { .. }), "{event:?}");
    }
    core.stop().await;
}

/// With no network the app still lists it: a tap on its notice looks for it.
#[tokio::test(flavor = "multi_thread")]
async fn a_text_is_listed_with_the_relay_away() {
    if !in_child("a_text_is_listed_with_the_relay_away") {
        return;
    }
    let text = Note::Text {
        text: "48 21\u{200B}".into(),
        title: None,
        ext: Ext::default(),
    };
    let mut sent = sent(text).await;
    let note = sent.taken().await.note.unwrap();
    assert_eq!(
        (note.link_host, note.text.as_deref()),
        (None, Some("48 21"))
    );
    sent.change(|state| {
        state.relay.as_mut().unwrap().url = "http://127.0.0.1:9".into();
    });
    let core = Core::open(options(&sent.home()).0).unwrap();
    core.start().await;
    let listed = async {
        while core.transfers().is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let listed = tokio::time::timeout(Duration::from_secs(5), listed).await;
    listed.expect("listed without waiting for the relay");
    let listed = core.transfers().remove(0);
    assert_eq!(listed.action, Some(Action::Button(Act::Copy)));
    core.stop().await;
}

/// The first send of a person is asked by the app: the extension does not even connect.
#[tokio::test(flavor = "multi_thread")]
async fn a_note_of_someone_not_accepted_is_not_taken() {
    if !in_child("a_note_of_someone_not_accepted_is_not_taken") {
        return;
    }
    let sent = sent(link()).await;
    sent.change(|state| {
        state.devices[0].kind = PairKind::Person;
        state.devices[0].accepted = false;
    });
    let connections = sent.relay.server.live_connections();
    let result = sent.extension(25).await.unwrap();
    assert!(result.note.is_none() && result.id.is_none());
    assert_eq!(sent.relay.server.live_connections(), connections);
    assert!(!sent.home().join("small").exists());
}

/// What the disk refuses is not lost: its sender is told nothing, and sends it again.
#[tokio::test(flavor = "multi_thread")]
async fn a_note_that_cannot_be_kept_is_not_acknowledged() {
    if !in_child("a_note_that_cannot_be_kept_is_not_acknowledged") {
        return;
    }
    let sent = sent(link()).await;
    // In the place of the folder: the disk refuses what is left for the app.
    fs::write(sent.home().join("small"), b"").unwrap();
    let extension = sent.extension(8);
    sent.put().await;
    let result = extension.await.unwrap();
    assert!(result.note.is_none() && result.id.is_none());
    fs::remove_file(sent.home().join("small")).unwrap();
    // It comes again and the app takes it as a new one.
    let core = Core::open(options(&sent.home()).0).unwrap();
    core.start().await;
    sent.put().await;
    eventually(|| !core.transfers().is_empty()).await;
    assert_eq!(
        core.note_link(&hex::encode(sent.transfer)).as_deref(),
        Some(LINK)
    );
    core.stop().await;
}
