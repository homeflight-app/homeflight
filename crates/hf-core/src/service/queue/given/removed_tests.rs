#![allow(clippy::unwrap_used)]

use std::sync::Arc;
use std::time::Duration;

use hf_crypto::keys::Signer;
use hf_delivery::{Action, SendState, WaitReason};

use super::super::home;
use crate::api::{Core, Direction, Event, EventSink, NoSurface, Options, Platform};
use crate::card::tests::state_at;
use crate::history::{Outbox, Record};
use crate::outgoing::Spool;
use crate::state::{self, Device, PairKind, Store, identity_key};
use crate::vault::FileVault;

struct Quiet;

impl EventSink for Quiet {
    fn on_event(&self, _: Event) {}
}

fn paired(kind: PairKind, now: u64) -> Device {
    let other = state_at(now);
    Device {
        identity: hex::encode(identity_key(&other).unwrap().public()),
        name: "other".into(),
        card: other.card.clone().unwrap(),
        kind,
        ..Device::default()
    }
}

/// A home with one send to the first of its two devices, a person, which the second, its own computer, holds.
fn home_with_a_held_send(dir: &std::path::Path, id: [u8; 16]) -> (Core, Device, Device) {
    let core = Core::open(Options {
        home: dir.to_owned(),
        platform: Platform::Linux,
        vault: Arc::new(FileVault::new(dir.join("master.key"))),
        events: Arc::new(Quiet),
        inbox: dir.join("inbox"),
        surface: Arc::new(NoSurface),
    })
    .unwrap();
    let now = state::now();
    let (person, computer) = (paired(PairKind::Person, now), paired(PairKind::Own, now));
    let mut state = core.inner.store.load().unwrap();
    state.devices = vec![person.clone(), computer.clone()];
    core.inner.store.save(&state).unwrap();
    let spool = Spool::create(&home(&core), id, "one", 1, "b", now, now + 7 * 24 * 3600);
    let mut spool = spool.unwrap();
    spool.add(1, &[1]).unwrap();
    spool.set_head(vec![1]).unwrap();
    core.history().put(Record {
        id: hex::encode(id),
        direction: Direction::Sent,
        peer: person.identity.clone(),
        peer_name: "b".into(),
        names: vec!["one".into()],
        bytes: 1,
        state: SendState::Waiting(WaitReason::DeviceOn),
        updated: now,
        folder: None,
        path: None,
        outbox: Some(Outbox {
            expires: now + 7 * 24 * 3600,
            held_by: Some(computer.identity.clone()),
            files: Vec::new(),
            both_open: false,
            mailed_until: 0,
            manifest_hash: None,
        }),
        note: None,
        action: Action::Show,
    });
    (core, person, computer)
}

/// The queue tries the send between the save without the person and the end of their sends: it is cancelled all the
/// same, and the computer that holds it is told to let it go.
#[tokio::test(flavor = "multi_thread")]
async fn a_try_while_its_person_is_removed_does_not_end_the_send() {
    let tmp = tempfile::TempDir::new().unwrap();
    let id = [7; 16];
    let (core, person, computer) = home_with_a_held_send(tmp.path(), id);
    // The removal stops here, once it has saved.
    let sends = core.inner.sends.lock().await;
    let (remover, to) = (core.clone(), core.destinations());
    let to = to.into_iter().find(|d| d.id.starts_with(&person.identity));
    let removal = tokio::spawn(async move { remover.remove_destination(&to.unwrap().id).await });
    while core.inner.store.load().unwrap().devices.len() == 2 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let claim = core.claim(&hex::encode(id)).unwrap();
    let trier = core.clone();
    let mut attempt = tokio::spawn(async move { trier.attempt(claim, None).await });
    let _ = tokio::time::timeout(Duration::from_secs(1), &mut attempt).await;
    drop(sends);
    removal.await.unwrap().unwrap();
    let state = core.transfers().remove(0).state;
    assert!(matches!(state, SendState::Cancelled(_)), "{state:?}");
    let owed = core.inner.queue.given.owed().clone();
    let told = owed.iter().filter(|o| o.cancel && o.transfer == id);
    assert!(told.map(|o| &o.to).eq([&computer.identity]), "not told");
}
