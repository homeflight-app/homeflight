//! What the vectors do not show: budgets carried into nested decoders and signed items bounded before decoding.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod support;

use hf_proto::Error;
use hf_proto::cbor::{write_array_head, write_bytes, write_map_head, write_uint};
use hf_proto::common::{Ext, Signed};
use hf_proto::control::Control;
use hf_proto::identity::card::SignedCard;
use hf_proto::push::{PushKey, PushKeys, WakeToken};
use support::load;

fn vector(family: &str, name: &str) -> Vec<u8> {
    load(family)
        .into_iter()
        .find(|v| v.name == name)
        .unwrap()
        .cbor()
}

/// A `card-update` whose card body has one more key, 99, holding `levels` nested arrays.
fn card_update(levels: usize) -> Vec<u8> {
    let card = SignedCard::decode(&vector("signatures", "card")).unwrap();
    let mut body = card.body().to_vec();
    body[0] += 1; // one more entry in a map of fewer than 24
    write_uint(&mut body, 99);
    body.extend(std::iter::repeat_n(0x81, levels));
    body.push(0);
    let mut signed = Vec::new();
    write_array_head(&mut signed, 2);
    write_bytes(&mut signed, &body);
    write_bytes(&mut signed, card.sig());
    let mut map = Vec::new();
    write_map_head(&mut map, 2);
    write_uint(&mut map, 1);
    write_uint(&mut map, 7);
    write_uint(&mut map, 2);
    map.extend(signed);
    map
}

#[test]
fn control_decode_keeps_the_manifest_budget() {
    // signed array, manifest, control map, signed card, card map: 5 levels before the arrays.
    assert!(matches!(
        Control::decode(&card_update(11)),
        Ok(Control::CardUpdate(_))
    ));
    assert_eq!(Control::decode(&card_update(12)), Err(Error::BadRequest));
}

#[test]
fn embedded_signed_items_are_bounded_before_decoding() {
    // A card body longer than 8 KiB fails on its length, even when what it holds is malformed.
    let mut signed = Vec::new();
    write_array_head(&mut signed, 2);
    write_bytes(&mut signed, &[0xff; 8 * 1024]);
    write_bytes(&mut signed, &[0; 64]);
    let mut map = Vec::new();
    write_map_head(&mut map, 2);
    write_uint(&mut map, 1);
    write_uint(&mut map, 7);
    write_uint(&mut map, 2);
    map.extend(signed);
    assert_eq!(Control::decode(&map), Err(Error::BadRequest));
}

#[test]
fn a_wake_token_seals_at_least_one_byte() {
    let token = |sealed: Vec<u8>| WakeToken {
        key_id: 1,
        expires: 2,
        sealed,
        ext: Ext::default(),
    };
    assert!(WakeToken::decode(&token(vec![0]).encode()).is_ok());
    assert_eq!(
        WakeToken::decode(&token(Vec::new()).encode()),
        Err(Error::BadRequest)
    );
}

#[test]
fn checks_on_local_values_do_not_overflow() {
    let keys = PushKeys {
        keys: vec![PushKey {
            not_after: u64::MAX,
            ..PushKey::default()
        }],
        issued: u64::MAX - 1,
        ext: Ext::default(),
    };
    let keys = Signed::new(keys, [0; 64])
        .verify_with(&hf_proto::common::VerifyCap::for_hf_crypto(), |_| true)
        .unwrap();
    assert_eq!(PushKeys::check(&keys, 0), Err(Error::Rejected));
}
