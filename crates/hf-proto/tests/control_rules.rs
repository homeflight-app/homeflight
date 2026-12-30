//! Structural rules of the control messages (wire.md §7.2, §2.2 rule 4, §13): enumerated fields, counts
//! and lengths, and malformed maps.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod support;

use hf_proto::Error;
use hf_proto::common::Ext;
use hf_proto::control::{
    Cancel, ChunkRetry, Control, Decline, Guardians, PushRegistration, WakeNotice, WakeTokens,
};
use hf_proto::identity::card::SignedCard;
use support::load;

fn card() -> SignedCard {
    let v = load("signatures")
        .into_iter()
        .find(|v| v.name == "card")
        .unwrap();
    SignedCard::decode(&v.cbor()).unwrap()
}

fn wake_token() -> Vec<u8> {
    let v = load("wake-token")
        .into_iter()
        .find(|v| v.name == "wake-token-relation")
        .unwrap();
    v.cbor()
}

/// `{1: ty, 2: transfer}` plus `rest`, encoded by hand.
fn raw_map(ty: u8, rest: &[u8]) -> Vec<u8> {
    let mut out = vec![0xa2 + u8::from(!rest.is_empty()), 0x01, ty, 0x02, 0x50];
    out.extend_from_slice(&[7; 16]);
    out.extend_from_slice(rest);
    out
}

#[test]
fn malformed_control_maps_fail() {
    let bad: [Vec<u8>; 6] = [
        vec![0xa1, 0x02, 0x00],     // no key 1
        vec![0xa1, 0x01, 0x40],     // key 1 not a uint
        raw_map(23, &[0x03, 0xf7]), // undefined inside an unknown type
        raw_map(1, &[]),            // ack without keys 3 and 4
        vec![0x80],                 // not a map
        raw_map(23, &[0x01, 0x00]), // keys out of order
    ];
    for b in bad {
        assert_eq!(
            Control::decode(&b),
            Err(Error::BadRequest),
            "{}",
            hex::encode(&b)
        );
    }
}

fn rejects(bytes: &[u8]) {
    assert_eq!(
        Control::decode(bytes),
        Err(Error::BadRequest),
        "{}",
        hex::encode(bytes)
    );
}

#[test]
fn quota_control_types_decode_as_unknown() {
    for ty in [11, 12] {
        let map = raw_map(ty, &[]);
        assert!(matches!(
            Control::decode(&map),
            Ok(Control::Unknown { ty: found, .. }) if found == u64::from(ty)
        ));
    }
}

#[test]
fn enumerated_fields_and_ranges_are_checked() {
    let t = [5; 16];
    let ext = Ext::default;
    for map in [
        Decline {
            transfer: t,
            reason: 6,
            ext: ext(),
        }
        .encode(),
        Cancel {
            transfer: t,
            reason: 0,
            ext: ext(),
        }
        .encode(),
        raw_map(16, &[0x03, 0x17]), // error code 23
    ] {
        let c = Control::decode(&map).unwrap();
        assert_eq!(c.encode(), map);
    }
    let Control::Decline(d) = Control::decode(
        &Decline {
            transfer: t,
            reason: 6,
            ext: ext(),
        }
        .encode(),
    )
    .unwrap() else {
        panic!("not a decline")
    };
    assert_eq!(d.reason, 6);
    let Control::Error(e) = Control::decode(&raw_map(16, &[0x03, 0x17])).unwrap() else {
        panic!("not an error")
    };
    assert_eq!(e.code, Error::Unknown(23));
    let retry = |chunks: Vec<u64>, attempt| ChunkRetry {
        transfer: t,
        chunks,
        attempt,
        ext: ext(),
    };
    assert!(Control::decode(&retry(vec![1, 16384], 3).encode()).is_ok());
    rejects(&retry(vec![0], 1).encode());
    rejects(&retry(vec![16385], 1).encode());
    rejects(&retry(vec![1; 65], 1).encode());
    rejects(&retry(vec![], 1).encode());
    rejects(&retry(vec![1], 4).encode());
}

#[test]
fn text_and_byte_lengths_are_checked() {
    let notice = |fetch, media_type| WakeNotice {
        fetch,
        media_type,
        ..WakeNotice::default()
    };
    rejects(&notice(5, None).encode());
    rejects(&notice(1, Some("a".repeat(65))).encode());
    rejects(&notice(1, Some(String::new())).encode());
}

fn registration(issued: u64, valid_until: u64) -> PushRegistration {
    PushRegistration {
        service: 1,
        token: "ab".into(),
        topic: "t".into(),
        environment: 2,
        relay: "https://r".into(),
        issued,
        valid_until,
        ..PushRegistration::default()
    }
}

#[test]
fn push_registration_is_valid_for_at_most_seven_days() {
    let week = 7 * 24 * 3600;
    assert!(Control::decode(&registration(1000, 1000 + week).encode()).is_ok());
    rejects(&registration(1000, 1001 + week).encode());
    rejects(
        &PushRegistration {
            service: 3,
            ..registration(0, 0)
        }
        .encode(),
    );
    rejects(
        &PushRegistration {
            environment: 0,
            ..registration(0, 0)
        }
        .encode(),
    );
    rejects(
        &PushRegistration {
            topic: "a".repeat(256),
            ..registration(0, 0)
        }
        .encode(),
    );
    rejects(
        &PushRegistration {
            token: "a".repeat(513),
            ..registration(0, 0)
        }
        .encode(),
    );
}

#[test]
fn counted_arrays_are_limited() {
    let tokens = |n| WakeTokens {
        tokens: vec![wake_token(); n],
        ..WakeTokens::default()
    };
    assert!(Control::decode(&tokens(8).encode()).is_ok());
    rejects(&tokens(9).encode());
    rejects(&tokens(0).encode());
    let guardians = |n| Guardians {
        cards: vec![card(); n],
        issued: 1,
        ..Guardians::default()
    };
    assert!(Control::decode(&guardians(8).encode()).is_ok());
    assert!(Control::decode(&guardians(0).encode()).is_ok());
    rejects(&guardians(9).encode());
}

#[test]
fn wake_tokens_must_be_small_maps() {
    let mut big = vec![0xa1, 0x01, 0x59, 0x04, 0x00];
    big.extend_from_slice(&[0; 1024]);
    for token in [vec![0x40], big] {
        rejects(
            &WakeTokens {
                tokens: vec![token],
                ..WakeTokens::default()
            }
            .encode(),
        );
    }
}
