//! Hold instructions sealed to a guardian's prekey with [`seal_hold`] and opened with [`open_hold`]
//! (wire.md §5.1, §5.2 rule 1): a bad signature, another guardian's key 9, a past `hold_until` and a
//! foreign prekey are all refused.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::missing_panics_doc,
    missing_docs
)]

use hf_crypto::Error;
use hf_crypto::envelope::{PrekeySecret, open_hold, seal_hold};
use hf_crypto::ids::device_id;
use hf_crypto::keys::{IdentityKey, Signer};
use hf_proto::common::Id16;
use hf_proto::holder::HoldInstructions;
use hf_proto::identity::card::{Card, RelayEntry, SignedCard};
use hf_proto::identity::prekey::{Prekey, SignedPrekey};

const NOW: u64 = 1_797_120_000;
const DAY: u64 = 86_400;

fn key() -> IdentityKey {
    IdentityKey::generate().unwrap()
}

fn prekey(key: &IdentityKey, secret: &PrekeySecret) -> SignedPrekey {
    key.sign(Prekey {
        identity: key.public(),
        created: NOW - 3600,
        recipient: secret.recipient(),
        ..Prekey::default()
    })
}

fn card(key: &IdentityKey, secret: &PrekeySecret) -> SignedCard {
    key.sign(Card {
        identity: key.public(),
        name: "target".into(),
        prekey: prekey(key, secret),
        relays: vec![RelayEntry {
            origin: "https://relay.example.org".into(),
            ..RelayEntry::default()
        }],
        issued: NOW - 3600,
        ..Card::default()
    })
}

struct Guardian {
    prekey: SignedPrekey,
    secret: PrekeySecret,
    device: Id16,
}

fn guardian() -> Guardian {
    let identity = key();
    let secret = PrekeySecret::generate();
    Guardian {
        prekey: prekey(&identity, &secret),
        device: device_id(&identity.public()),
        secret,
    }
}

fn instructions(guardian: &Guardian, sender: &IdentityKey) -> HoldInstructions {
    let target = key();
    let target_secret = PrekeySecret::generate();
    HoldInstructions {
        transfer_id: [1; 16],
        sender: sender.public(),
        target: card(&target, &target_secret),
        send_token: [2; 16],
        hold_until: NOW + DAY,
        objects: 1,
        total_bytes: 128,
        holder: guardian.device,
        ..HoldInstructions::default()
    }
}

#[test]
fn hold_round_trip() {
    let g = guardian();
    let sender = key();
    let i = instructions(&g, &sender);
    let bytes = seal_hold(&i, &sender, &g.prekey).unwrap();
    let opened = open_hold(&bytes, &[(NOW - 3600, g.secret)], &g.device, NOW).unwrap();
    assert_eq!(opened, i);
}

#[test]
fn hold_for_another_guardian_is_refused() {
    let g = guardian();
    let other = guardian();
    let sender = key();
    let i = instructions(&other, &sender);
    let bytes = seal_hold(&i, &sender, &g.prekey).unwrap();
    assert_eq!(
        open_hold(&bytes, &[(NOW - 3600, g.secret)], &g.device, NOW).err(),
        Some(Error::Rejected)
    );
}

#[test]
fn hold_in_the_past_is_refused() {
    for hold_until in [NOW - 1, NOW] {
        let g = guardian();
        let sender = key();
        let mut i = instructions(&g, &sender);
        i.hold_until = hold_until;
        let bytes = seal_hold(&i, &sender, &g.prekey).unwrap();
        assert_eq!(
            open_hold(&bytes, &[(NOW - 3600, g.secret)], &g.device, NOW).err(),
            Some(Error::Rejected),
            "hold_until {hold_until}"
        );
    }
}

#[test]
fn hold_with_a_bad_signature_is_refused() {
    let g = guardian();
    let sender = key();
    let i = instructions(&g, &sender);
    let impostor = key();
    let bytes = seal_hold(&i, &impostor, &g.prekey).unwrap();
    assert_eq!(
        open_hold(&bytes, &[(NOW - 3600, g.secret)], &g.device, NOW).err(),
        Some(Error::Rejected)
    );
}

#[test]
fn hold_opens_only_with_the_guardians_prekey() {
    let g = guardian();
    let sender = key();
    let i = instructions(&g, &sender);
    let bytes = seal_hold(&i, &sender, &g.prekey).unwrap();
    let wrong = PrekeySecret::generate();
    assert_eq!(
        open_hold(&bytes, &[(NOW - 3600, wrong)], &g.device, NOW).err(),
        Some(Error::Rejected)
    );
    let earlier = PrekeySecret::generate();
    let opened = open_hold(
        &bytes,
        &[(NOW - 7200, earlier), (NOW - 3600, g.secret)],
        &g.device,
        NOW,
    );
    assert_eq!(opened, Ok(i));
}
