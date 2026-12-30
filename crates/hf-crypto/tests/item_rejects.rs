//! Rejects of the device items: a card whose prekey belongs to
//! another identity, is badly signed or is from the future; holder instructions with a bad target or a
//! bad outer signature; and a card signed over its exact bytes by a mailbox key the card names.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod support;

use hf_crypto::envelope::PrekeySecret;
use hf_crypto::keys::{IdentityKey, MailboxKey, Signer};
use hf_crypto::sign::sign_raw;
use hf_crypto::{Error, verify};
use hf_proto::common::{Signable, Signed};
use hf_proto::holder::HoldInstructions;
use hf_proto::identity::card::{Card, RelayEntry, SignedCard};
use hf_proto::identity::prekey::{Prekey, SignedPrekey};
use support::items::{NOW, ORIGIN};

const SKEW: u64 = 48 * 3600;

fn key() -> IdentityKey {
    IdentityKey::generate().unwrap()
}

fn prekey_at(key: &IdentityKey, created: u64) -> SignedPrekey {
    key.sign(Prekey {
        identity: key.public(),
        created,
        recipient: PrekeySecret::generate().recipient(),
        ..Prekey::default()
    })
}

fn card_with(key: &IdentityKey, prekey: SignedPrekey) -> SignedCard {
    key.sign(Card {
        identity: key.public(),
        prekey,
        ..Card::default()
    })
}

fn card(key: &IdentityKey) -> SignedCard {
    card_with(key, prekey_at(key, NOW))
}

/// The same value with one bit of its signature flipped.
fn tampered<T: Signable + Clone>(s: &Signed<T>) -> Signed<T> {
    let mut sig = *s.sig();
    sig[5] ^= 1;
    Signed::new(s.unverified().clone(), sig)
}

#[test]
fn card_prekey_rejects() {
    let (a, b) = (key(), key());
    assert!(verify::card(card(&a), NOW).is_ok());
    let foreign = card_with(&a, prekey_at(&b, NOW));
    assert_eq!(verify::card(foreign, NOW), Err(Error::Rejected));
    let bad_prekey = card_with(&a, tampered(&prekey_at(&a, NOW)));
    assert_eq!(verify::card(bad_prekey, NOW), Err(Error::Rejected));
    assert_eq!(verify::card(tampered(&card(&a)), NOW), Err(Error::Rejected));

    // §3.2 rule 3: at most 48 hours in the future, alone or inside a card.
    assert!(verify::prekey(prekey_at(&a, NOW + SKEW), NOW).is_ok());
    let future = prekey_at(&a, NOW + SKEW + 1);
    assert_eq!(verify::prekey(future.clone(), NOW), Err(Error::Rejected));
    assert_eq!(
        verify::card(card_with(&a, future), NOW),
        Err(Error::Rejected)
    );
}

#[test]
fn hold_rejects() {
    let (sender, target) = (key(), key());
    let hold = |target: SignedCard| HoldInstructions {
        sender: sender.public(),
        target,
        ..HoldInstructions::default()
    };
    assert!(verify::hold(sender.sign(hold(card(&target))), NOW).is_ok());
    let bad_target = sender.sign(hold(tampered(&card(&target))));
    assert_eq!(verify::hold(bad_target, NOW), Err(Error::Rejected));
    let bad_outer = tampered(&sender.sign(hold(card(&target))));
    assert_eq!(verify::hold(bad_outer, NOW), Err(Error::Rejected));
}

#[test]
fn a_mailbox_key_cannot_sign_a_card() {
    let (identity, mailbox) = (key(), MailboxKey::generate().unwrap());
    let value = Card {
        identity: identity.public(),
        prekey: prekey_at(&identity, NOW),
        relays: vec![RelayEntry {
            origin: ORIGIN.into(),
            mailbox: hf_crypto::ids::mailbox_id(&mailbox.public()),
            mailbox_key: mailbox.public(),
            ..RelayEntry::default()
        }],
        ..Card::default()
    };
    let honest = identity.sign(value.clone());
    let sig = sign_raw(&mailbox, "homeflight/v1/card", honest.body());
    let forged = Signed::new(value, sig);
    assert_eq!(forged.body(), honest.body());
    assert_eq!(verify::card(forged, NOW), Err(Error::Rejected));
    assert!(verify::card(honest, NOW).is_ok());
}
