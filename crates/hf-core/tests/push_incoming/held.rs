//! The notice of what a guardian holds for another: whose it is, and never more than is known.

use hf_core::api::PushShown;
use hf_core::replies::{Finished, Received};
use hf_core::state::{Device, PairKind};
use hf_crypto::envelope::seal_control;
use hf_crypto::keys::{IdentityKey, Signer};
use hf_proto::common::Ext;
use hf_proto::control::WakeNotice;
use hf_proto::identity::card::{Card, RelayEntry};

use super::notice::{PAIRED, Phone, TRANSFER, now, seal};

/// The card feature of a device that holds for others.
const GUARDS: u64 = 16;

const ANA: [u8; 16] = [6; 16];

fn ana() -> IdentityKey {
    IdentityKey::from_seed(&[5; 32])
}

/// `phone`, whose "Desk" is a guardian, and which knows the person "Ana" and an own "Tablet".
fn guarded() -> Phone {
    let phone = Phone::new();
    let card = Card {
        identity: phone.peer.public(),
        prekey: phone.peer.sign((*phone.prekey_of(&phone.peer)).clone()),
        features: vec![GUARDS],
        name: "Desk".into(),
        relays: vec![RelayEntry {
            origin: "https://relay.example".into(),
            ..RelayEntry::default()
        }],
        ..Card::default()
    };
    let card = hex::encode(phone.peer.sign(card).encode());
    phone.change(|state| {
        state.devices[0].card = card;
        state.devices.push(Device {
            identity: hex::encode(ana().public()),
            name: "Ana".into(),
            kind: PairKind::Person,
            accepted: true,
            issued: hex::encode(ANA),
            ..Device::default()
        });
        state.devices.push(Device {
            identity: hex::encode(tablet().public()),
            name: "Tablet".into(),
            ..Device::default()
        });
    });
    phone
}

fn tablet() -> IdentityKey {
    IdentityKey::from_seed(&[8; 32])
}

/// A notice that `signer` signs, of a transfer of `of`.
fn held(
    phone: &Phone,
    signer: &IdentityKey,
    token: [u8; 16],
    of: &IdentityKey,
    files: u64,
) -> Vec<u8> {
    let notice = WakeNotice {
        transfer: TRANSFER,
        files,
        bytes: 4096,
        fetch: 2,
        media_type: None,
        sender: Some(of.public()),
        ext: Ext::default(),
    };
    let to = phone.prekey();
    let seal = seal(signer, &to, token, now() + 3600);
    seal_control(&seal, notice.encode()).unwrap().head
}

fn says(from: &str, count: u64) -> PushShown {
    PushShown::Notice {
        from: from.into(),
        count,
        bytes: 4096,
        fetch: true,
        tap: false,
        mine: false,
        photos: false,
    }
}

#[tokio::test]
async fn a_note_is_of_who_sent_it_and_files_are_not_counted() {
    let phone = guarded();
    for (of, name) in [(ana(), "Ana"), (tablet(), "Tablet")] {
        let note = held(&phone, &phone.peer, PAIRED, &of, 0);
        assert_eq!(phone.shown(&note).await, says(name, 0));
        let files = held(&phone, &phone.peer, PAIRED, &of, 1);
        assert_eq!(phone.shown(&files).await, says("", 1));
    }
}

#[tokio::test]
async fn one_not_known_or_not_accepted_is_not_named() {
    let phone = guarded();
    let note = |of: &IdentityKey| held(&phone, &phone.peer, PAIRED, of, 0);
    let stranger = IdentityKey::from_seed(&[4; 32]);
    assert_eq!(phone.shown(&note(&stranger)).await, says("", 1));
    phone.change(|s| s.devices[1].accepted = false);
    assert_eq!(phone.shown(&note(&ana())).await, says("", 1));
    phone.change(|s| {
        s.devices[1].accepted = true;
        s.devices[1].ended_by_peer = true;
    });
    assert_eq!(phone.shown(&note(&ana())).await, says("", 1));
}

/// Only a guardian of the user is believed about who sent it.
#[tokio::test]
async fn a_person_cannot_pass_for_another() {
    let phone = guarded();
    for of in [tablet(), IdentityKey::from_seed(&[3; 32])] {
        for files in [0, 1] {
            let payload = held(&phone, &ana(), ANA, &of, files);
            assert_eq!(phone.shown(&payload).await, says("Ana", files));
        }
    }
    // An own device that holds for nobody.
    phone.change(|s| s.devices[0].card = String::new());
    let payload = held(&phone, &phone.peer, PAIRED, &ana(), 0);
    assert_eq!(phone.shown(&payload).await, says("", 1));
}

#[tokio::test]
async fn one_received_already_is_not_announced_again() {
    let phone = guarded();
    let files = held(&phone, &phone.peer, PAIRED, &ana(), 1);
    let finished = |sender| Finished {
        transfer: TRANSFER,
        sender,
        manifest_hash: [0; 32],
        at: now(),
        dir: std::path::PathBuf::new(),
    };
    let mut received = Received::open(&phone.home(), now()).unwrap();
    received.add(finished(phone.peer.public())).unwrap();
    assert_eq!(phone.shown(&files).await, says("", 1), "another sender's");
    received.add(finished(ana().public())).unwrap();
    assert_eq!(phone.shown(&files).await, PushShown::Fixed);
}
