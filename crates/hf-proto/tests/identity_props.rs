//! Property tests for the identity messages: built values round-trip, and every mutated vector an identity
//! decoder accepts re-encodes to the same bytes and is a well-formed item.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod support;

use hf_proto::common::{Signed, check_item};
use hf_proto::identity::card::{Card, Guardian, IrohNode, RelayEntry, SignedCard};
use hf_proto::identity::contact_view::{RelationSync, TokenRotate};
use hf_proto::identity::prekey::{Prekey, SignedPrekey};
use hf_proto::pairing::Grant;
use proptest::prelude::*;
use std::sync::LazyLock;
use support::load;

static SEEDS: LazyLock<Vec<Vec<u8>>> = LazyLock::new(|| {
    let mut out = Vec::new();
    for family in ["contacts", "signatures"] {
        for v in load(family).iter().filter(|v| v.accept()) {
            out.extend(v.cbor.as_ref().map(|_| v.cbor()));
            out.extend(v.parts.iter().map(|p| hex::decode(&p.cbor).unwrap()));
        }
    }
    out
});

fn check_all(x: &[u8]) -> Result<(), TestCaseError> {
    let round_trips: [(&str, Option<Vec<u8>>); 4] = [
        ("prekey", SignedPrekey::decode(x).ok().map(|v| v.encode())),
        ("card", SignedCard::decode(x).ok().map(|v| v.encode())),
        ("rotate", TokenRotate::decode(x).ok().map(|v| v.encode())),
        ("sync", RelationSync::decode(x).ok().map(|v| v.encode())),
    ];
    for (name, encoded) in round_trips {
        if let Some(encoded) = encoded {
            prop_assert_eq!(&encoded[..], x, "{} does not round-trip", name);
            prop_assert!(check_item(x).is_ok(), "{} accepted a malformed item", name);
        }
    }
    Ok(())
}

fn key() -> impl Strategy<Value = [u8; 32]> {
    any::<[u8; 32]>()
}

fn time() -> impl Strategy<Value = u64> {
    0..1u64 << 40
}

fn prekey(identity: [u8; 32]) -> impl Strategy<Value = SignedPrekey> {
    (time(), "age1pq1[a-z0-9]{1,40}", any::<[u8; 64]>()).prop_map(
        move |(created, recipient, sig)| {
            let p = Prekey {
                identity,
                created,
                recipient,
                ..Prekey::default()
            };
            Signed::new(p, sig)
        },
    )
}

fn relay() -> impl Strategy<Value = RelayEntry> {
    ("https://[a-z]{1,20}", any::<[u8; 16]>(), key()).prop_map(|(origin, mailbox, mailbox_key)| {
        RelayEntry {
            origin,
            mailbox,
            mailbox_key,
            ..RelayEntry::default()
        }
    })
}

prop_compose! {
    fn card(identity: [u8; 32])(
        seq in any::<u64>(),
        name in "[a-zA-Zé ]{1,20}",
        platform in 1..=6u64,
        features in prop::collection::vec(any::<u64>(), 0..8),
        wake in 0..=2u64,
        nse_budget in any::<u64>(),
        prekey in prekey(identity),
        node in (key(), time()),
        relays in prop::collection::vec(relay(), 1..=4),
        guardian in proptest::option::of((any::<u64>(), any::<u64>())),
        issued in time(),
        sig in any::<[u8; 64]>(),
    ) -> SignedCard {
        let iroh = IrohNode { node_id: node.0, created: node.1, ..IrohNode::default() };
        let guardian = guardian.map(|(max_bytes, max_hold)| Guardian { max_bytes, max_hold, ..Guardian::default() });
        let card = Card {
            identity, seq, name, platform, features, wake, nse_budget, prekey, iroh, relays, guardian,
            issued, ..Card::default()
        };
        Signed::new(card, sig)
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn prekeys_round_trip(p in key().prop_flat_map(prekey)) {
        prop_assert_eq!(SignedPrekey::decode(&p.encode()), Ok(p));
    }

    #[test]
    fn cards_round_trip(c in key().prop_flat_map(card)) {
        prop_assert_eq!(SignedCard::decode(&c.encode()), Ok(c));
    }

    #[test]
    fn contact_maps_round_trip(
        relation in any::<[u8; 16]>(),
        number in any::<u64>(),
    ) {
        let t = TokenRotate { relation, token: relation, number, ..TokenRotate::default() };
        prop_assert_eq!(TokenRotate::decode(&t.encode()), Ok(t));
    }

    #[test]
    fn relation_syncs_round_trip(
        card in key().prop_flat_map(card),
        relation in any::<[u8; 16]>(),
        relation_type in 1..=2u64,
        tokens in any::<([u8; 16], [u8; 16])>(),
        grant in proptest::option::of((any::<[u8; 16]>(), "[a-z]{1,64}")),
        active in any::<bool>(),
        counter in any::<u64>(),
        accepted in any::<bool>(),
    ) {
        let grant = grant.map(|(folder, label)| Grant { folder, label, ..Grant::default() });
        let s = RelationSync {
            relation, relation_type, card, token_to_peer: tokens.0, token_from_peer: tokens.1, grant, active,
            counter, accepted, ext: hf_proto::common::Ext::default(),
        };
        prop_assert_eq!(RelationSync::decode(&s.encode()), Ok(s));
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1024))]

    #[test]
    fn mutated_vectors_round_trip_when_accepted(
        seed in any::<prop::sample::Index>(),
        edits in prop::collection::vec((any::<usize>(), any::<u8>(), any::<u8>()), 0..6),
    ) {
        let mut x = seed.get(&SEEDS).clone();
        for (at, byte, op) in edits {
            if x.is_empty() { x.push(byte); continue; }
            let i = at % x.len();
            match op % 4 {
                0 => x[i] ^= 1 << (byte % 8),
                1 => x[i] = byte,
                2 => x.insert(i, byte),
                _ => drop(x.remove(i)),
            }
        }
        check_all(&x)?;
    }
}
