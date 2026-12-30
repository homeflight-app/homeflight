//! The identity vectors (wire.md §3): every card and prekey in `spec/vectors/` and every control map of
//! `contacts.json` decodes and re-encodes byte for byte; the structural rejects fail with the expected
//! error. What needs hashing is named below and left to `hf-crypto` and `hf-identity`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod support;

use hf_proto::common::{Signable, Signed};
use hf_proto::identity::card::{Card, SignedCard};
use hf_proto::identity::contact_view::{RelationSync, TokenRotate};
use hf_proto::identity::prekey::{Prekey, SignedPrekey};
use support::{Vector, load};

/// Contacts vectors whose outcome is decided by the relation state (held counters and token numbers, who
/// the paired device is), not by the bytes: they must decode, and `hf-identity` decides the rest.
const STATE_ONLY: [&str; 2] = ["token-rotate-stale", "relation-sync-stale"];

/// Decodes `bytes` as the CDDL rule `rule` and returns its re-encoding.
fn round_trip(rule: &str, bytes: &[u8]) -> Vec<u8> {
    match rule {
        "signed-card" => SignedCard::decode(bytes).unwrap().encode(),
        "card" => Card::decode(bytes).unwrap().encode(),
        "prekey" => Prekey::decode(bytes).unwrap().encode(),
        "signed-prekey" => SignedPrekey::decode(bytes).unwrap().encode(),
        other => panic!("unhandled rule {other}"),
    }
}

/// The signature outputs of a vector: the exact signed message and the hash input (§2.3).
fn check_signature<T: Signable>(v: &Vector, signed: &Signed<T>) {
    let sig = &v.outputs["signature"];
    let sig = if sig.is_object() { sig } else { &v.outputs };
    let hex_of = |k: &str| hex::decode(sig[k].as_str().unwrap()).unwrap();
    assert_eq!(sig["domain"], T::DOMAIN, "{}", v.name);
    assert_eq!(
        signed.signed_bytes(),
        hex_of("signed_message"),
        "{}",
        v.name
    );
    assert_eq!(signed.sig().to_vec(), hex_of("signature"), "{}", v.name);
    assert_eq!(
        signed.hash_input(),
        [signed.body(), &signed.sig()[..]].concat()
    );
    assert_eq!(signed.unverified().bytes_to_sign(), signed.signed_bytes());
}

#[test]
fn prekey_and_card_signature_vectors() {
    for v in load("signatures") {
        match v.cddl.as_deref() {
            Some("signed-prekey") if v.accept() => {
                let bytes = v.cbor();
                let prekey = SignedPrekey::decode(&bytes).unwrap();
                assert_eq!(prekey.encode(), bytes);
                check_signature(&v, &prekey);
            }
            Some("signed-card") => {
                let bytes = v.cbor();
                let card = SignedCard::decode(&bytes).unwrap();
                assert_eq!(card.encode(), bytes);
                check_signature(&v, &card);
                for part in &v.parts {
                    let part_bytes = hex::decode(&part.cbor).unwrap();
                    assert_eq!(round_trip(&part.cddl, &part_bytes), part_bytes);
                }
            }
            // Signature rejects need Ed25519 (hf-crypto); the prekey bytes themselves are well formed.
            Some("signed-prekey") => assert_eq!(v.error(), "rejected"),
            _ => {}
        }
    }
    for v in load("resend") {
        for part in v
            .parts
            .iter()
            .filter(|p| p.cddl == "prekey" || p.cddl == "signed-prekey")
        {
            let bytes = hex::decode(&part.cbor).unwrap();
            assert_eq!(round_trip(&part.cddl, &bytes), bytes, "{}", v.name);
        }
    }
}

fn check_contact(v: &Vector) {
    let bytes = v.cbor();
    match v.cddl.as_deref() {
        Some("token-rotate") => v.check(TokenRotate::decode(&bytes), TokenRotate::encode),
        Some("relation-sync") => {
            let decoded = RelationSync::decode(&bytes);
            if let Some(active) = v.outputs.get("active") {
                assert_eq!(decoded.as_ref().map(|s| s.active).ok(), active.as_bool());
            }
            v.check(decoded, RelationSync::encode);
        }
        other => panic!("{}: unhandled rule {other:?}", v.name),
    }
}

#[test]
fn contacts_vectors() {
    for v in load("contacts") {
        if STATE_ONLY.contains(&v.name.as_str()) {
            // Well formed: decodes and round-trips; the rejection is a state decision of hf-identity.
            let bytes = v.cbor();
            let encoded = match v.cddl.as_deref() {
                Some("token-rotate") => TokenRotate::decode(&bytes).unwrap().encode(),
                _ => RelationSync::decode(&bytes).unwrap().encode(),
            };
            assert_eq!(encoded, bytes, "{}", v.name);
            continue;
        }
        check_contact(&v);
    }
}
