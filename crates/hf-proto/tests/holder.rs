//! Holders (wire.md §5): hold heads and signed hold instructions. `spec/vectors/` has no hold vectors yet,
//! so these build them from the kind-1 head, a vector card and a vector wake token.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod support;

use hf_proto::Error;
use hf_proto::common::{Signable, Signed};
use hf_proto::envelope::header::Head;
use hf_proto::holder::{HoldHead, HoldInstructions, ObjectZero, SignedHold};
use hf_proto::identity::card::SignedCard;
use hf_proto::limits::{CHUNK_OBJECT_MAX, HEAD_MAX};
use support::load;

fn kind1_head() -> Vec<u8> {
    let v = load("manifest")
        .into_iter()
        .find(|v| v.name == "manifest-kind1")
        .unwrap();
    v.output_hex("head")
}

fn hold_head() -> HoldHead {
    HoldHead {
        instructions: vec![0xaa; 300],
        head: Head::decode(&kind1_head()).unwrap(),
        ..HoldHead::default()
    }
}

fn instructions() -> HoldInstructions {
    let card = load("signatures")
        .into_iter()
        .find(|v| v.name == "card")
        .unwrap();
    let token = load("wake-token")
        .into_iter()
        .find(|v| v.name == "wake-token-self")
        .unwrap();
    let head = hold_head().head;
    HoldInstructions {
        transfer_id: head.header.transfer_id,
        sender: [2; 32],
        target: SignedCard::decode(&card.cbor()).unwrap(),
        send_token: [4; 16],
        wake_token: Some(token.cbor()),
        hold_until: 1_797_200_000,
        objects: head.header.chunk_count + 1,
        total_bytes: 12345,
        holder: [9; 16],
        ..HoldInstructions::default()
    }
}

#[test]
fn hold_head_round_trips_and_is_told_from_a_head() {
    let h = hold_head();
    let bytes = h.encode();
    assert_eq!(HoldHead::decode(&bytes), Ok(h.clone()));
    assert_eq!(ObjectZero::decode(&bytes), Ok(ObjectZero::Hold(h.clone())));
    assert_eq!(ObjectZero::decode(&bytes).unwrap().encode(), bytes);
    let plain = kind1_head();
    let o = ObjectZero::decode(&plain).unwrap();
    assert_eq!(o, ObjectZero::Head(h.head));
    assert_eq!(o.encode(), plain);
    assert_eq!(HoldHead::decode(&plain), Err(Error::BadRequest));
}

#[test]
fn hold_head_rejects() {
    let h = hold_head();
    let empty = HoldHead {
        instructions: Vec::new(),
        ..h.clone()
    };
    assert_eq!(HoldHead::decode(&empty.encode()), Err(Error::BadRequest));
    let big = HoldHead {
        instructions: vec![0; 4 * 1024 * 1024],
        ..h.clone()
    };
    assert_eq!(HoldHead::decode(&big.encode()), Err(Error::BadRequest));
    // `{0: [3], ...}`: a critical key this version does not know.
    let mut crit = h.encode();
    crit[0] += 1;
    crit.splice(1..1, [0x00, 0x81, 0x03]);
    assert_eq!(ObjectZero::decode(&crit), Err(Error::CriticalUnknown));
    // Key 1 a header and key 2 a head: neither form.
    let mut mixed = vec![0xa2, 0x01];
    mixed.extend_from_slice(&h.head.header.encode());
    mixed.push(0x02);
    mixed.extend_from_slice(&h.head.encode());
    assert_eq!(ObjectZero::decode(&mixed), Err(Error::BadRequest));
}

#[test]
fn signed_hold_round_trips_with_its_domain() {
    let i = instructions();
    assert_eq!(HoldInstructions::decode(&i.encode()), Ok(i.clone()));
    let signed = Signed::new(i.clone(), [6; 64]);
    let decoded = SignedHold::decode(&signed.encode()).unwrap();
    assert_eq!(decoded, signed);
    assert_eq!(i.bytes_to_sign(), decoded.signed_bytes());
    assert!(decoded.signed_bytes().starts_with(b"homeflight/v1/hold\0"));
    let without_token = HoldInstructions {
        wake_token: None,
        ..i
    };
    assert_eq!(
        HoldInstructions::decode(&without_token.encode()),
        Ok(without_token)
    );
}

#[test]
fn hold_instructions_reject() {
    let i = instructions();
    for objects in [0, 16386] {
        let bad = HoldInstructions {
            objects,
            ..i.clone()
        };
        assert_eq!(
            HoldInstructions::decode(&bad.encode()),
            Err(Error::BadRequest)
        );
    }
    assert!(
        HoldInstructions::decode(
            &HoldInstructions {
                objects: 16385,
                ..i.clone()
            }
            .encode()
        )
        .is_ok()
    );
    let bad_token = HoldInstructions {
        wake_token: Some(vec![0x40]),
        ..i.clone()
    };
    assert_eq!(
        HoldInstructions::decode(&bad_token.encode()),
        Err(Error::BadRequest)
    );
    let late = HoldInstructions {
        hold_until: 1 << 40,
        ..i.clone()
    };
    assert_eq!(
        HoldInstructions::decode(&late.encode()),
        Err(Error::BadRequest)
    );
    // Drop key 9 (the last entry: 0x09, 0x50 and 16 bytes) and fix the map head.
    let mut no_holder = i.encode();
    no_holder.truncate(no_holder.len() - 18);
    no_holder[0] -= 1;
    assert_eq!(HoldInstructions::decode(&no_holder), Err(Error::BadRequest));
}

#[test]
fn holder_checks_the_instructions_against_the_head() {
    let i = instructions();
    let head = hold_head().head;
    let now = i.hold_until;
    let check = |i: &HoldInstructions, holder: &[u8; 16], now| {
        let v = Signed::new(i.clone(), [0; 64])
            .verify_with(&hf_proto::common::VerifyCap::for_hf_crypto(), |_| true)
            .unwrap();
        HoldInstructions::check(&v, &head, holder, now)
    };
    assert_eq!(check(&i, &[9; 16], now), Ok(()));
    assert_eq!(check(&i, &[8; 16], now), Err(Error::Rejected));
    assert_eq!(check(&i, &[9; 16], now + 1), Err(Error::Rejected));
    let other = HoldInstructions {
        transfer_id: [0; 16],
        ..i.clone()
    };
    assert_eq!(check(&other, &[9; 16], now), Err(Error::Rejected));
    let more = HoldInstructions {
        objects: i.objects + 1,
        ..i.clone()
    };
    assert_eq!(check(&more, &[9; 16], now), Err(Error::Rejected));
    // Key 8 is at most a head and `objects - 1` chunk objects.
    let most = HEAD_MAX + (i.objects - 1) * CHUNK_OBJECT_MAX;
    let full = HoldInstructions {
        total_bytes: most,
        ..i.clone()
    };
    assert_eq!(check(&full, &[9; 16], now), Ok(()));
    let over = HoldInstructions {
        total_bytes: most + 1,
        ..i
    };
    assert_eq!(check(&over, &[9; 16], now), Err(Error::Rejected));
}
