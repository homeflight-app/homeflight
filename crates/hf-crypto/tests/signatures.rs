//! `spec/vectors/signatures.json` (wire.md §2.3, §14): every domain signs and verifies its exact bytes;
//! bad signature, wrong domain, missing separator, non-canonical S, small-order key, non-canonical key,
//! non-canonical R and small-order R are rejected; and verification uses the body as received, never a
//! re-encoding.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod support;

use hf_crypto::envelope::PrekeySecret;
use hf_crypto::keys::{IdentityKey, Signer};
use hf_crypto::sign::sign_raw;
use hf_crypto::{Error, sign, verify};
use hf_proto::cbor::{write_array_head, write_bytes};
use hf_proto::common::signing_input;
use hf_proto::identity::prekey::{Prekey, SignedPrekey};
use serde_json::Value;
use support::items::{NOW, authorities, verify_item};
use support::{accept, arr, cbor, hex_at, load, unhex};

fn check_accept(v: &Value) {
    let name = v["name"].as_str().unwrap();
    let out = &v["outputs"];
    let key = IdentityKey::from_seed(&arr(&v["inputs"]["signer_seed"]));
    let public = arr(&out["signer_public_key"]);
    assert_eq!(key.public(), public, "{name}");
    let domain = out["domain"].as_str().unwrap();
    let message = unhex(&out["message"]);
    let signed_message = unhex(&out["signed_message"]);
    assert_eq!(signing_input(domain, &message), signed_message, "{name}");
    let sig: [u8; 64] = arr(&out["signature"]);
    assert_eq!(sign_raw(&key, domain, &message), sig, "{name}");
    assert!(sign::verify(&public, domain, &message, &sig), "{name}");
    assert!(
        sign::verify_message(&public, &signed_message, &sig),
        "{name}"
    );
    if let Some(rule) = v["cddl"].as_str() {
        let result = verify_item(rule, &cbor(v), &authorities(), NOW);
        assert_eq!(result, Some(Ok(())), "{name}");
    }
}

fn check_reject(v: &Value) {
    let name = v["name"].as_str().unwrap();
    let inputs = &v["inputs"];
    let public = arr(&inputs["public_key"]);
    let domain = inputs["domain"].as_str().unwrap();
    let message = unhex(&inputs["message"]);
    let sig = arr(&inputs["signature"]);
    assert!(!sign::verify(&public, domain, &message, &sig), "{name}");
    assert_eq!(v["error"], "rejected", "{name}");
    let signed = SignedPrekey::decode(&cbor(v)).unwrap();
    assert_eq!(signed.body(), message, "{name}");
    assert_eq!(verify::prekey(signed, NOW), Err(Error::Rejected), "{name}");
}

#[test]
fn signature_vectors() {
    let vectors = load("signatures");
    for v in &vectors {
        if accept(v) {
            check_accept(v);
        } else {
            check_reject(v);
        }
    }
    let rejects = vectors.iter().filter(|v| !accept(v)).count();
    assert_eq!(rejects, 8);
}

/// `[body, sig]` with the body as given.
fn signed_bytes(body: &[u8], sig: &[u8; 64]) -> Vec<u8> {
    let mut out = Vec::new();
    write_array_head(&mut out, 2);
    write_bytes(&mut out, body);
    write_bytes(&mut out, sig);
    out
}

#[test]
fn verification_uses_the_received_bytes() {
    let key = IdentityKey::generate().unwrap();
    let local = key.sign(Prekey {
        identity: key.public(),
        created: NOW,
        recipient: PrekeySecret::generate().recipient(),
        ..Prekey::default()
    });
    // The body with an unknown key 99 (empty bstr) appended: map head a3 -> a4. A decoder keeps the key
    // only to re-encode it; a verifier that re-encoded a value without it would accept a signature over
    // the shorter body.
    let mut extended = local.body().to_vec();
    assert_eq!(extended[0], 0xa3);
    extended[0] = 0xa4;
    extended.extend_from_slice(&[0x18, 0x63, 0x40]);
    let forged = SignedPrekey::decode(&signed_bytes(&extended, local.sig())).unwrap();
    assert_eq!(forged.unverified().identity, key.public());
    assert_eq!(verify::prekey(forged, NOW), Err(Error::Rejected));

    // Signed over the received bytes, unknown key included, it verifies.
    let sig = sign_raw(&key, "homeflight/v1/prekey", &extended);
    let honest = SignedPrekey::decode(&signed_bytes(&extended, &sig)).unwrap();
    let verified = verify::prekey(honest, NOW).unwrap();
    assert_eq!(verified.signed().body(), extended);
    assert!(verify::prekey(local, NOW).is_ok());
}

#[test]
fn wrong_key_and_tampered_body_are_rejected() {
    let v = support::find("signatures", "prekey");
    let message = hex_at(&v, "outputs", "message");
    let sig = arr(&v["outputs"]["signature"]);
    let other = IdentityKey::generate().unwrap().public();
    assert!(!sign::verify(
        &other,
        "homeflight/v1/prekey",
        &message,
        &sig
    ));
    let mut tampered = message.clone();
    *tampered.last_mut().unwrap() ^= 1;
    assert!(!sign::verify(
        &arr(&v["outputs"]["signer_public_key"]),
        "homeflight/v1/prekey",
        &tampered,
        &sig
    ));
}
