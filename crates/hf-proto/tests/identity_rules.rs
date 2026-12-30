//! Structural rules of the identity messages (wire.md §2.2, §3, §13), each checked by editing a vector.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod support;

use hf_proto::Error;
use hf_proto::common::Signed;
use hf_proto::identity::card::{Card, SignedCard};
use hf_proto::identity::contact_view::RelationSync;
use support::load;

/// The card of the `relation-sync` vector.
fn card() -> SignedCard {
    let v = load("contacts")
        .into_iter()
        .find(|v| v.name == "relation-sync")
        .unwrap();
    RelationSync::decode(&v.cbor()).unwrap().card
}

#[test]
fn card_fields_are_checked() {
    let card = card().unverified().clone();
    let check = |edit: &dyn Fn(&mut hf_proto::identity::card::Card)| {
        let mut c = card.clone();
        edit(&mut c);
        SignedCard::decode(&Signed::new(c, [0; 64]).encode()).map(|_| ())
    };
    assert_eq!(check(&|_| {}), Ok(()));
    assert_eq!(
        check(&|c| {
            c.platform = 7;
            c.wake = 3;
        }),
        Ok(())
    );
    assert_eq!(
        check(&|c| {
            let mut prekey = c.prekey.unverified().clone();
            prekey.identity = [7; 32];
            c.prekey = Signed::new(prekey, *c.prekey.sig());
        }),
        Err(Error::BadRequest)
    );
    assert_eq!(check(&|c| c.relays.clear()), Err(Error::BadRequest));
    let fifth = card.relays[0].clone();
    assert_eq!(
        check(&|c| c.relays.resize(5, fifth.clone())),
        Err(Error::BadRequest)
    );
    assert_eq!(check(&|c| c.name = "x".repeat(65)), Err(Error::BadRequest));
    assert_eq!(
        check(&|c| c.features = vec![1, 2, 99]),
        Ok(()),
        "unknown features are ignored"
    );
}

#[test]
fn unknown_platform_and_wake_are_kept() {
    let mut c = card().unverified().clone();
    c.platform = 7;
    c.wake = 3;
    let bytes = Signed::new(c, [0; 64]).encode();
    let decoded = SignedCard::decode(&bytes).unwrap();
    assert_eq!(decoded.unverified().platform, 7);
    assert_eq!(decoded.unverified().wake, 3);
    assert_eq!(decoded.encode(), bytes);
}

/// Card key 12 and feature 17 are reserved (§3.3): a card that still carries them is accepted as any card
/// with an unknown key and feature, and is written back byte for byte.
#[test]
fn the_reserved_key_and_feature_are_ignored() {
    let mut c = card().unverified().clone();
    c.features = vec![1, 17];
    c.issued = 1;
    let mut bytes = c.encode();
    // Key 13 is last (`0x0d 0x01`): key 12, with what an older device wrote there, goes before it.
    let at = bytes.len() - 2;
    assert_eq!(bytes[at..], [0x0d, 0x01]);
    let old = [
        0x0c, 0xa3, 0x01, 0x44, 10, 0, 0, 1, 0x02, 0x19, 0x20, 0xfb, 0x03, 0x01,
    ];
    bytes.splice(at..at, old);
    bytes[0] += 1;
    let read = Card::decode(&bytes).unwrap();
    assert_eq!(read.features, [1, 17]);
    assert_eq!(read.ext.unknown(), [(12, old[1..].to_vec())]);
    assert_eq!(read.encode(), bytes);
}

#[test]
fn control_map_checks_its_type() {
    let v = load("contacts");
    let bytes = |name: &str| v.iter().find(|v| v.name == name).unwrap().cbor();
    let mut s = RelationSync::decode(&bytes("relation-sync")).unwrap();
    s.relation_type = 3;
    assert_eq!(RelationSync::decode(&s.encode()), Err(Error::BadRequest));
    // `a8 01 0f`: type 15; any other type is refused.
    let mut m = bytes("relation-sync");
    m[2] = 0x16;
    assert_eq!(RelationSync::decode(&m), Err(Error::BadRequest));
}
