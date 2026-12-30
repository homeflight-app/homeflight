//! A receipt of a send that ended.

use std::sync::Arc;

use hf_crypto::ids::device_id;
use hf_crypto::keys::{IdentityKey, Signer};
use hf_delivery::{Action, SendState};
use hf_proto::common::{Ext, Hash32};
use hf_proto::control::Ack;
use hf_proto::envelope::manifest::{KIND_CONTROL, Manifest};

use super::*;
use crate::api::{Direction, Event, EventSink, NoSurface, Options, Platform};
use crate::history::{Outbox, Record};
use crate::state::{self, Device, PairKind};
use crate::vault::FileVault;

struct Quiet;

impl EventSink for Quiet {
    fn on_event(&self, _: Event) {}
}

const ID: Id16 = [7; 16];
const HASH: Hash32 = [2; 32];

/// What `target` signs to `guardian` when it has [`ID`] with this `hash`.
fn signed(target: &IdentityKey, guardian: &PublicKey, hash: Hash32) -> Vec<u8> {
    let ack = Ack {
        transfer: ID,
        manifest_hash: hash,
        received: 1000,
        receipt: None,
        ext: Ext::default(),
    };
    let manifest = Manifest {
        transfer_id: [9; 16],
        kind: KIND_CONTROL,
        sender: target.public(),
        recipient: device_id(guardian),
        created: 1000,
        expires: 2000,
        prekey_created: 1000,
        control: Some(ack.encode()),
        ..Manifest::default()
    };
    target.sign(manifest).encode()
}

/// A device with the own devices `keys`.
fn opened(home: &std::path::Path, keys: &[IdentityKey]) -> Core {
    opened_on(Platform::Linux, home, keys)
}

fn opened_on(platform: Platform, home: &std::path::Path, keys: &[IdentityKey]) -> Core {
    let core = Core::open(Options {
        home: home.to_owned(),
        platform,
        vault: Arc::new(FileVault::new(home.join("master.key"))),
        events: Arc::new(Quiet),
        inbox: home.join("inbox"),
        surface: Arc::new(NoSurface),
    })
    .unwrap();
    let mut state = core.inner.store.load().unwrap();
    for key in keys {
        state.devices.push(Device {
            identity: hex::encode(key.public()),
            kind: PairKind::Own,
            ..Device::default()
        });
    }
    core.inner.store.save(&state).unwrap();
    core.inner.queue.given.open(home);
    core
}

/// The send [`ID`] to `to` ended as `state`: what was sealed is gone.
fn ended(core: &Core, to: &PublicKey, state: SendState) {
    let (id, now) = (hex::encode(ID), state::now());
    core.history().put(Record {
        id,
        direction: Direction::Sent,
        peer: hex::encode(to),
        peer_name: "c".into(),
        names: vec!["file".into()],
        bytes: 1,
        state,
        updated: now,
        folder: None,
        path: None,
        outbox: Some(Outbox {
            files: Vec::new(),
            expires: now + 60,
            held_by: None,
            both_open: false,
            mailed_until: 0,
            manifest_hash: None,
        }),
        note: None,
        action: Action::Show,
    });
    let home = core.home();
    let mut spool = Spool::create(&home, ID, "file", 1, "c", now, now + 60).unwrap();
    spool.set_manifest_hash(HASH);
    spool.set_head(vec![1]).unwrap();
    drop(spool);
    core.forget(ID);
    assert!(Spool::open(&home, ID).is_err());
}

#[tokio::test]
async fn a_late_receipt_makes_an_expired_send_delivered() {
    let tmp = tempfile::TempDir::new().unwrap();
    let [b, c] = [3, 4].map(|n| IdentityKey::from_seed(&[n; 32]));
    let (guardian, to) = (b.public(), c.public());
    let (good, other) = (signed(&c, &guardian, HASH), signed(&c, &guardian, [8; 32]));
    let core = opened(tmp.path(), &[b, c]);
    let state = || core.history().sent(&hex::encode(ID)).unwrap().state;
    let list = tmp.path().join("owed.json");
    let told = || std::fs::read_to_string(&list).is_ok_and(|l| l.contains(&hex::encode(guardian)));

    ended(&core, &to, SendState::Expired(state::now()));
    core.clone().take_receipt(guardian, ID, other).await;
    assert!(matches!(state(), SendState::Expired(_)), "another manifest");
    assert!(!told());
    core.clone().take_receipt(guardian, ID, good.clone()).await;
    assert!(matches!(state(), SendState::Delivered(_)));
    assert!(told(), "the guardian does not know that it may stop");

    // Again, when the guardian did not hear it; and one the user cancelled, which it did not take back.
    let now = state::now();
    for as_it_was in [SendState::Delivered(now), SendState::Cancelled(now)] {
        std::fs::remove_file(&list).unwrap();
        ended(&core, &to, as_it_was);
        core.clone().take_receipt(guardian, ID, good.clone()).await;
        assert!(matches!(state(), SendState::Delivered(_)));
        assert!(told());
    }
}

/// The `cancel` came after the last object: the file is there, and its target says so.
#[tokio::test]
async fn a_late_ack_makes_a_cancelled_send_delivered() {
    let tmp = tempfile::TempDir::new().unwrap();
    let [b, c] = [3, 4].map(|n| IdentityKey::from_seed(&[n; 32]));
    let (other, to) = (b.public(), c.public());
    let core = opened(tmp.path(), &[b, c]);
    let state = || core.history().sent(&hex::encode(ID)).unwrap().state;
    let now = state::now();
    for as_it_was in [SendState::Cancelled(now), SendState::Expired(now)] {
        ended(&core, &to, as_it_was.clone());
        core.clone().take_mailed_ack(other, ID, HASH).await;
        core.clone().take_mailed_ack(to, ID, [8; 32]).await;
        assert_eq!(state(), as_it_was, "not its target, or another manifest");
        core.clone().take_mailed_ack(to, ID, HASH).await;
        assert!(matches!(state(), SendState::Delivered(_)));
    }
    ended(&core, &to, SendState::Declined(now));
    core.clone().take_mailed_ack(to, ID, HASH).await;
    assert_eq!(state(), SendState::Declined(now));
}

/// The user cleared the list: the guardian is told to stop all the same, and nothing comes back to the list.
#[tokio::test]
async fn a_late_receipt_of_a_cleared_send_is_answered_out_of_sight() {
    let tmp = tempfile::TempDir::new().unwrap();
    let keys = || [3, 4].map(|n| IdentityKey::from_seed(&[n; 32]));
    let [b, c] = keys();
    let (guardian, to) = (b.public(), c.public());
    let receipt = signed(&c, &guardian, HASH);
    let core = opened(tmp.path(), &[b, c]);
    ended(&core, &to, SendState::Cancelled(state::now()));
    core.clear_history().await.unwrap();
    assert_eq!(core.transfers(), []);
    let kept = core.history().sent(&hex::encode(ID)).unwrap();
    assert!(kept.names.is_empty() && kept.peer_name.is_empty());
    drop(core);

    let core = opened(tmp.path(), &[]);
    core.clone().take_receipt(guardian, ID, receipt).await;
    let owed = std::fs::read_to_string(tmp.path().join("owed.json")).unwrap();
    assert!(owed.contains(&hex::encode(guardian)));
    core.clone().take_mailed_ack(to, ID, HASH).await;
    assert_eq!(core.transfers(), []);

    // Nobody says it any more once its time has passed.
    core.history().list(state::now() + 2 * 3600);
    assert!(core.history().sent(&hex::encode(ID)).is_none());
}

#[tokio::test]
async fn a_list_that_cannot_be_written_is_not_cleared() {
    let tmp = tempfile::TempDir::new().unwrap();
    let c = IdentityKey::from_seed(&[4; 32]);
    let to = c.public();
    let core = opened(tmp.path(), &[c]);
    ended(&core, &to, SendState::Cancelled(state::now()));
    let copy = tmp.path().join("history.sealed.copy");
    std::fs::remove_file(&copy).unwrap();
    std::fs::create_dir_all(copy.join("in the way")).unwrap();
    let off = crate::api::Settings {
        keep_history: false,
        ..core.settings()
    };
    assert!(core.clear_history().await.is_err());
    // Turning the history off clears it: it is not off while the disk still has it.
    assert!(core.set_settings(off).await.is_err());
    assert!(core.settings().keep_history);
    let saved = core.inner.store.load().unwrap();
    assert!(saved.settings.keep_history, "the next start forgets it");
    assert_eq!(core.transfers().len(), 1);
    std::fs::remove_dir_all(&copy).unwrap();
    core.clear_history().await.unwrap();
    assert_eq!(core.transfers(), []);
}

/// A phone whose app is not opened for a month: the list alone says that a file is still in the inbox.
#[tokio::test]
async fn what_a_phone_has_not_saved_outlives_the_30_days() {
    for (platform, left) in [(Platform::Ios, 1), (Platform::Linux, 0)] {
        let tmp = tempfile::TempDir::new().unwrap();
        let core = opened_on(platform, tmp.path(), &[]);
        let then = state::now() - 31 * 24 * 3600;
        for (id, direction, path) in [
            ("in the inbox", Direction::Received, Some("inbox".into())),
            ("saved", Direction::Received, None),
            ("sent", Direction::Sent, None),
        ] {
            core.history().put(Record {
                id: id.into(),
                direction,
                peer: "b".into(),
                peer_name: "b".into(),
                names: vec!["file".into()],
                bytes: 1,
                state: SendState::Delivered(then),
                updated: then,
                folder: None,
                path,
                outbox: None,
                note: None,
                action: Action::Show,
            });
        }
        drop(core);
        let core = opened_on(platform, tmp.path(), &[]);
        let listed = core.transfers();
        assert_eq!(listed.len(), left);
        assert!(listed.iter().all(|t| t.id == "in the inbox"));
        core.received_stored("in the inbox").await;
        assert_eq!(core.transfers(), []);
    }
}
