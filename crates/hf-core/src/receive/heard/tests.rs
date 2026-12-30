#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use hf_proto::common::{Hash32, Id16, PublicKey};
use hf_proto::control::{FolderEntry, Folders};
use hf_proto::identity::card::SignedCard;
use tokio::sync::mpsc;
use tokio::time::timeout;

use super::keep;
use crate::api::{Core, Event, EventSink, NoSurface, Options, Platform};
use crate::control::Reply;
use crate::replies::{Answer, Replier};
use crate::service::links::Links;
use crate::service::relations::What;
use crate::state::{self, Device, Relay, Store};
use crate::vault::FileVault;

struct Quiet;

impl EventSink for Quiet {
    fn on_event(&self, _: Event) {}
}

fn core(home: &Path) -> Core {
    Core::open(Options {
        home: home.to_owned(),
        platform: Platform::Linux,
        vault: Arc::new(FileVault::new(home.join("master.key"))),
        events: Arc::new(Quiet),
        inbox: home.join("inbox"),
        surface: Arc::new(NoSurface),
    })
    .unwrap()
}

/// The card of `core`. It names a relay; nothing is asked of this one.
fn card_of(core: &Core) -> SignedCard {
    let mut state = core.inner.store.load().unwrap();
    state.relay = Some(Relay {
        url: "http://127.0.0.1:9".into(),
        dev: true,
        ..Relay::default()
    });
    crate::card::replace_card(&mut state, state::now()).unwrap();
    SignedCard::decode(&hex::decode(state.card.unwrap()).unwrap()).unwrap()
}

/// Something that answers for `core`, to nobody.
async fn replier_of(core: &Core) -> Replier {
    let mine = core.inner.store.load().unwrap();
    let (links, _source) = Links::open(&mine, true, Arc::default(), Arc::default(), None, None)
        .await
        .unwrap();
    let (messages, _) = mpsc::unbounded_channel();
    Replier::new(mine, links.iroh().unwrap(), None, messages)
}

#[tokio::test]
async fn what_an_own_device_said_before_it_ended_the_pair_is_not_kept_after() {
    let tmp = tempfile::TempDir::new().unwrap();
    let (a, b) = (core(&tmp.path().join("a")), core(&tmp.path().join("b")));
    let card = card_of(&b);
    let from = card.unverified().identity;
    let device = Device {
        identity: hex::encode(from),
        ended_by_peer: true,
        ..Device::default()
    };
    a.edit_state(|s| s.devices.push(device)).await.unwrap();
    let replier = replier_of(&a).await;
    let folder = FolderEntry {
        folder_id: [1; 16],
        label: "photos".into(),
        ..FolderEntry::default()
    };
    let folders = Folders {
        folders: vec![folder],
        issued: state::now(),
        ..Folders::default()
    };
    // The second time the pair holds: it is kept.
    for ended in [true, false] {
        a.edit_state(|s| s.devices[0].ended_by_peer = ended)
            .await
            .unwrap();
        for said in [
            Reply::Card(Box::new(card.clone())),
            Reply::Folders(folders.clone()),
        ] {
            let answer = Answer {
                to: from,
                pipe: false,
                reply: said.clone(),
            };
            keep(&a, from, said, (answer, replier.clone()));
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        let kept = a.inner.store.load().unwrap();
        let none = (
            kept.devices[0].card.is_empty(),
            kept.devices[0].folders.is_empty(),
        );
        assert_eq!(none, (ended, ended));
    }
    a.stop().await;
}

/// One thread: what was heard waits for `changes` in the order it was heard.
#[tokio::test]
async fn what_a_stopping_core_heard_is_not_saved_after_it_stopped() {
    let tmp = tempfile::TempDir::new().unwrap();
    let (a, b) = (core(&tmp.path().join("a")), core(&tmp.path().join("b")));
    let card = card_of(&b);
    let from: PublicKey = hf_crypto::verify::card(card.clone(), state::now())
        .unwrap()
        .identity;
    let identity = hex::encode(from);
    a.edit_state(|s| {
        s.devices.push(Device {
            identity: identity.clone(),
            ..Device::default()
        });
    })
    .await
    .unwrap();
    let replier = replier_of(&a).await;
    let ids: (Id16, Hash32) = ([1; 16], [2; 32]);
    let ack = Reply::Ack {
        transfer: ids.0,
        manifest_hash: ids.1,
    };
    let key = (identity, [What::Folders as u8; 16]);
    a.inner.said.sent(key.clone(), 7, ids, state::now());

    let changes = a.inner.changes.lock().await;
    assert!(a.said_acked(&from, &ack));
    let answer = Answer {
        to: from,
        pipe: false,
        reply: ack.clone(),
    };
    let list = Reply::Card(Box::new(card));
    keep(&a, from, list, (answer, replier));
    // A pairing that is about to store its pair.
    let pairing = a.clone();
    a.inner.aside.asked(async move {
        let _ = pairing.edit_state(|s| s.settings.open_links = true).await;
    });
    tokio::task::yield_now().await;
    a.stop().await;
    // A connection that is still ending hears one more.
    a.inner.said.sent(key, 7, ids, state::now());
    assert!(a.said_acked(&from, &ack));
    drop(changes);
    tokio::task::yield_now().await;
    // Fair: whoever was waiting for the lock has had it and left.
    drop(a.inner.changes.lock().await);

    let kept = a.inner.store.load().unwrap();
    assert_eq!(kept.devices[0].folders_confirmed, 0, "the ack was saved");
    assert!(kept.devices[0].card.is_empty(), "the card was saved");
    assert!(!kept.settings.open_links, "the pairing was saved");
    // What the user asks of a stopped core is.
    a.edit_state(|s| s.devices[0].folders_confirmed = 9)
        .await
        .unwrap();
    let kept = a.inner.store.load().unwrap();
    assert_eq!(kept.devices[0].folders_confirmed, 9);
}

#[tokio::test]
async fn a_send_that_ended_leaves_no_silences() {
    let tmp = tempfile::TempDir::new().unwrap();
    let a = core(tmp.path());
    let queue = &a.inner.queue;
    assert_eq!(queue.silences("guardian", [1; 16], 1), 1);
    assert_eq!(queue.silences("guardian", [2; 16], 1), 1);
    a.forget([1; 16]);
    assert_eq!(queue.silences("guardian", [1; 16], 0), 0);
    assert_eq!(queue.silences("guardian", [2; 16], 0), 1);
}

#[tokio::test]
async fn a_stop_does_not_wait_for_what_only_sleeps() {
    let tmp = tempfile::TempDir::new().unwrap();
    let a = core(tmp.path());
    let sleep = || tokio::time::sleep(Duration::from_secs(30));
    a.spare(sleep());
    a.inner.aside.asked(sleep());
    a.aside(async {});
    tokio::task::yield_now().await;
    let quick = Duration::from_millis(500);
    assert!(timeout(quick, a.stop()).await.is_ok(), "asleep");
    assert!(timeout(quick, a.stop()).await.is_ok(), "nothing left");
}
