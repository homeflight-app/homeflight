//! The fresh-prekey box of a card query reply: round trip, wrong token or asker, tampering,
//! short input, and the prekey's bytes not in the box.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use hf_crypto::Error;
use hf_crypto::envelope::PrekeySecret;
use hf_crypto::keys::{IdentityKey, Signer};
use hf_crypto::prekey_box;
use hf_proto::common::SendToken;
use hf_proto::identity::prekey::{Prekey, SignedPrekey};

fn signed_prekey() -> SignedPrekey {
    let key = IdentityKey::generate().unwrap();
    key.sign(Prekey {
        identity: key.public(),
        created: 1,
        recipient: PrekeySecret::generate().recipient(),
        ..Prekey::default()
    })
}

const TOKEN: SendToken = [7; 16];
const ASKER: [u8; 16] = [9; 16];

#[test]
fn round_trip() {
    let prekey = signed_prekey();
    let boxed = prekey_box::seal(&TOKEN, &ASKER, &prekey).unwrap();
    let opened = prekey_box::open(&TOKEN, &ASKER, &boxed).unwrap();
    assert_eq!(opened.encode(), prekey.encode());
}

#[test]
fn wrong_token_is_rejected() {
    let prekey = signed_prekey();
    let boxed = prekey_box::seal(&TOKEN, &ASKER, &prekey).unwrap();
    assert_eq!(
        prekey_box::open(&[8; 16], &ASKER, &boxed),
        Err(Error::Rejected)
    );
}

#[test]
fn wrong_asker_is_rejected() {
    let prekey = signed_prekey();
    let boxed = prekey_box::seal(&TOKEN, &ASKER, &prekey).unwrap();
    assert_eq!(
        prekey_box::open(&TOKEN, &[10; 16], &boxed),
        Err(Error::Rejected)
    );
}

#[test]
fn flipped_byte_is_rejected() {
    let prekey = signed_prekey();
    let mut boxed = prekey_box::seal(&TOKEN, &ASKER, &prekey).unwrap();
    let last = boxed.len() - 1;
    boxed[last] ^= 1;
    assert_eq!(
        prekey_box::open(&TOKEN, &ASKER, &boxed),
        Err(Error::Rejected)
    );
}

#[test]
fn short_input_is_rejected() {
    let short = [0u8; 39];
    assert_eq!(
        prekey_box::open(&TOKEN, &ASKER, &short),
        Err(Error::Rejected)
    );
}

#[test]
fn box_does_not_contain_the_prekey() {
    let prekey = signed_prekey();
    let encoded = prekey.encode();
    let boxed = prekey_box::seal(&TOKEN, &ASKER, &prekey).unwrap();
    assert!(
        !boxed
            .windows(encoded.len())
            .any(|w| w == encoded.as_slice()),
        "the encoded signed prekey is in the box"
    );
}
