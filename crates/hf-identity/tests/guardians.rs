//! Guardian PCs (wire.md §3.5 rule 2, §5): the paired device of a relation vouches for its owner's
//! guardian PCs; only a later `issued` replaces them; the contact uses them for holds, card and wake-token
//! queries and `peer-removed` only; and a dropped guardian stays out.

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::sync::{Mutex, OnceLock};

use hf_crypto::envelope::PrekeySecret;
use hf_crypto::keys::{IdentityKey, Signer};
use hf_crypto::verify;
use hf_identity::Guardians;
use hf_proto::Error;
use hf_proto::common::{Ext, PublicKey, Verified};
use hf_proto::control::{self, Ack, CardUpdate, Control, WakeTokens};
use hf_proto::identity::card::{Card, SignedCard};
use hf_proto::identity::prekey::Prekey;
use hf_proto::limits::GUARDIANS_PER_MESSAGE;

const NOW: u64 = 1_797_120_000;
/// One fixed prekey for every device, as the old `tests/common/mod.rs` had.
const PREKEY: &str =
    "AGE-SECRET-KEY-PQ-15V3SWR34CATH7LTX0ZYZFK8LARYTLTXCC82GFYH7SPZ0YCL6MGVQ5URTE9";

struct Device {
    key: IdentityKey,
    card: Verified<Card>,
}

fn make(i: usize) -> &'static Device {
    let mut seed = [7u8; 32];
    seed[..8].copy_from_slice(&(i as u64).to_le_bytes());
    let key = IdentityKey::from_seed(&seed);
    let prekey = key.sign(Prekey {
        identity: key.public(),
        created: NOW,
        recipient: PrekeySecret::from_secret(PREKEY).unwrap().recipient(),
        ..Prekey::default()
    });
    let card = key.sign(Card {
        identity: key.public(),
        prekey,
        ..Card::default()
    });
    let card = verify::card(card, NOW).unwrap();
    Box::leak(Box::new(Device { key, card }))
}

/// Device number `i`, made the first time it is asked for.
fn dev(i: usize) -> &'static Device {
    static POOL: OnceLock<Mutex<Vec<&'static Device>>> = OnceLock::new();
    let mut pool = POOL.get_or_init(Mutex::default).lock().unwrap();
    while pool.len() <= i {
        let n = pool.len();
        pool.push(make(n));
    }
    pool[i]
}

fn pk(i: usize) -> PublicKey {
    dev(i).key.public()
}

fn vouched(cards: &[usize], issued: u64) -> control::Guardians {
    let cards: Vec<_> = cards
        .iter()
        .map(|&i| dev(i).card.signed().clone())
        .collect();
    Guardians::announce(NOW, cards, issued).unwrap()
}

/// A card of device `i` whose prekey was made `later` seconds after now.
fn future_card(i: usize, later: u64) -> SignedCard {
    let d = dev(i);
    let card = d.card.signed().unverified().clone();
    let prekey = Prekey {
        created: NOW + later,
        ..card.prekey.unverified().clone()
    };
    d.key.sign(Card {
        prekey: d.key.sign(prekey),
        ..card
    })
}

#[test]
fn only_the_paired_device_vouches_and_only_a_later_issued_wins() {
    let paired = pk(1);
    let mut g = Guardians::default();
    let msg = vouched(&[20, 21], 100);

    // Another of the person's devices is not the paired device: ignored.
    assert!(!g.accept(NOW, &paired, &pk(0), &msg));
    assert!(g.cards().next().is_none());

    // The paired device lists them.
    assert!(g.accept(NOW, &paired, &paired, &msg));
    let listed: Vec<_> = g.cards().map(|(who, _)| *who).collect();
    assert_eq!(listed.len(), 2);
    assert!(listed.contains(&pk(20)) && listed.contains(&pk(21)));

    // An equal or an earlier `issued` is ignored.
    assert!(!g.accept(NOW, &paired, &paired, &msg));
    assert!(!g.accept(NOW, &paired, &paired, &vouched(&[20], 99)));

    // A later one replaces the list.
    assert!(g.accept(NOW, &paired, &paired, &vouched(&[21], 101)));
    assert!(!g.is_guardian(&pk(20)));
    assert!(g.is_guardian(&pk(21)));
}

#[test]
fn a_guardian_is_used_for_holds_queries_and_removals_only() {
    let mut g = Guardians::default();
    assert!(g.accept(NOW, &pk(1), &pk(1), &vouched(&[20], 100)));

    assert!(g.is_guardian(&pk(20)));
    assert!(g.may_send(&pk(20), &Control::WakeTokens(WakeTokens::default())));
    let update = CardUpdate {
        card: dev(20).card.signed().clone(),
        ext: Ext::default(),
    };
    assert!(g.may_send(&pk(20), &Control::CardUpdate(Box::new(update))));
    assert!(!g.may_send(&pk(20), &Control::Ack(Ack::default())));
    assert!(!g.may_send(&pk(0), &Control::WakeTokens(WakeTokens::default())));
}

#[test]
fn a_dropped_guardian_is_never_listed_again() {
    let mut g = Guardians::default();
    assert!(g.accept(NOW, &pk(1), &pk(1), &vouched(&[20], 100)));

    g.drop(&pk(20));
    assert!(!g.is_guardian(&pk(20)));

    // A later `guardians` does not bring it back; a new guardian in it is listed.
    assert!(g.accept(NOW, &pk(1), &pk(1), &vouched(&[20, 21], 101)));
    assert!(!g.is_guardian(&pk(20)));
    assert!(g.is_guardian(&pk(21)));
}

#[test]
fn announce_keeps_one_card_per_identity_and_at_most_eight() {
    let twice = Guardians::announce(
        NOW,
        [
            dev(20).card.signed().clone(),
            dev(20).card.signed().clone(),
            dev(21).card.signed().clone(),
        ],
        1,
    )
    .unwrap();
    assert_eq!(twice.cards.len(), 2);

    let nine: Vec<_> = (20..=28).map(|i| dev(i).card.signed().clone()).collect();
    assert_eq!(nine.len() as u64, GUARDIANS_PER_MESSAGE + 1);
    assert_eq!(
        Guardians::announce(NOW, nine, 1).unwrap_err(),
        Error::BadRequest
    );
}

/// A card of device `i` with `seq` and a prekey made `later` seconds after now.
fn card_with_seq(i: usize, seq: u64, later: u64) -> SignedCard {
    let d = dev(i);
    let card = d.card.signed().unverified().clone();
    let prekey = Prekey {
        created: NOW + later,
        ..card.prekey.unverified().clone()
    };
    d.key.sign(Card {
        seq,
        prekey: d.key.sign(prekey),
        ..card
    })
}

#[test]
fn the_highest_seq_of_two_cards_in_a_guardians_wins() {
    let mut g = Guardians::default();
    let sent = control::Guardians {
        cards: vec![card_with_seq(20, 2, 10), card_with_seq(20, 1, 20)],
        issued: 100,
        ..control::Guardians::default()
    };
    assert!(g.accept(NOW, &pk(1), &pk(1), &sent));
    let seqs: Vec<_> = g.cards().map(|(_, card)| card.unverified().seq).collect();
    assert_eq!(seqs, [2], "the highest seq wins, whatever its position");
}

#[test]
fn a_card_with_a_prekey_from_the_future_is_left_out() {
    // 3 days ahead of now: beyond the 48 h tolerance of §3.2 rule 3.
    let future = future_card(20, 3 * 86_400);

    // `announce` leaves it out and keeps the valid one.
    let msg =
        Guardians::announce(NOW, [future.clone(), dev(21).card.signed().clone()], 100).unwrap();
    assert_eq!(msg.cards.len(), 1);
    assert_eq!(msg.cards[0].unverified().identity, pk(21));

    // `accept` leaves it out while listing the valid one in the same message.
    let mut g = Guardians::default();
    let sent = control::Guardians {
        cards: vec![future, dev(21).card.signed().clone()],
        issued: 100,
        ..control::Guardians::default()
    };
    assert!(g.accept(NOW, &pk(1), &pk(1), &sent));
    assert!(!g.is_guardian(&pk(20)));
    assert!(g.is_guardian(&pk(21)));
}

#[test]
fn a_list_held_from_the_future_gives_way_to_the_next() {
    const DAY: u64 = 24 * 3600;
    let mut g = Guardians::default();
    let ahead = vouched(&[20], NOW + 3 * DAY);
    assert!(g.accept(NOW, &pk(1), &pk(1), &ahead));
    assert!(!g.accept(NOW, &pk(1), &pk(1), &ahead), "the same again");
    assert!(g.accept(NOW, &pk(1), &pk(1), &vouched(&[21], NOW)));
    assert!(!g.accept(NOW, &pk(1), &pk(1), &vouched(&[20], NOW - 1)));
    // Up to 48 h the order holds.
    assert!(g.accept(NOW, &pk(1), &pk(1), &vouched(&[20], NOW + 2 * DAY)));
    assert!(!g.accept(NOW, &pk(1), &pk(1), &vouched(&[21], NOW + 1)));
}
