//! `spec/vectors/notes.json`: kind-3 notes (§4.8), their limits (§13) and `receive-prefs` (§7.4). Accepted
//! items round-trip byte for byte; rejected ones fail with the expected error (or, for an unknown note
//! type, decode as unknown so that the receiver answers `unsupported` naming it).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod support;

use hf_proto::Error;
use hf_proto::common::{Verified, VerifyCap};
use hf_proto::control::{ReceivePrefs, unknown_answer};
use hf_proto::envelope::header::{EnvelopeHeader, Head};
use hf_proto::envelope::manifest::{Manifest, SignedManifest, open};
use hf_proto::envelope::note::Note;
use hf_proto::envelope::padme::padme;
use support::{Vector, load};

/// Device id of identity B, the recipient of every note transfer (`common.json`, `device-id`).
const DEVICE_B: &str = "e4a3552adea8aa62b8f3df029af4d06c";

fn now_of(v: &Vector) -> u64 {
    v.inputs["now"].as_u64().unwrap_or(1_797_120_000)
}

fn signed(v: &Vector) -> SignedManifest {
    SignedManifest::decode(&v.cbor()).unwrap()
}

/// Pads an encoded signed manifest as a sender does, without decoding it.
fn pad(item: &[u8]) -> Vec<u8> {
    let mut out = item.to_vec();
    out.resize(
        usize::try_from(padme(item.len() as u64).unwrap()).unwrap(),
        0,
    );
    out
}

fn check_accepted(v: &Vector) {
    let s = signed(v);
    assert_eq!(s.encode(), v.cbor(), "{}", v.name);
    assert_eq!(
        s.encode_padded(),
        v.output_hex("padded_plaintext"),
        "{}",
        v.name
    );
    let head = Head::decode(&v.output_hex("head")).unwrap();
    assert_eq!(head.manifest, v.output_hex("age_object"), "{}", v.name);
    let opened = open(
        &s.encode_padded(),
        &head.header,
        &s.unverified().recipient,
        now_of(v),
    )
    .unwrap();
    assert_eq!(
        opened
            .verify_with(&VerifyCap::for_hf_crypto(), |_| true)
            .map(Verified::into_signed),
        Ok(s.clone()),
        "{}",
        v.name
    );
    check_parts(v);
}

fn check_parts(v: &Vector) {
    for part in &v.parts {
        let bytes = hex::decode(&part.cbor).unwrap();
        match part.cddl.as_str() {
            "manifest" => assert_eq!(Manifest::decode(&bytes).unwrap().encode(), bytes),
            "note" => assert_eq!(Note::decode(&bytes).unwrap().encode(), bytes, "{}", v.name),
            "receive-prefs" => {
                assert_eq!(ReceivePrefs::decode(&bytes).unwrap().encode(), bytes);
            }
            "head" => assert_eq!(Head::decode(&bytes).unwrap().encode(), bytes),
            other => panic!("{}: unhandled part {other}", v.name),
        }
    }
}

fn check_manifest(v: &Vector) {
    let s = SignedManifest::decode(&v.cbor()).unwrap();
    assert_eq!(s.encode(), v.cbor(), "{}", v.name);
    if let Some(map) = s.unverified().note.as_deref() {
        assert!(Note::decode(map).is_ok(), "{}", v.name);
    }
    check_parts(v);
}

fn check_rejected(v: &Vector) {
    let device_b: [u8; 16] = hex::decode(DEVICE_B).unwrap().try_into().unwrap();
    let s = signed(v);
    let header = EnvelopeHeader::decode(&v.input_hex("header")).unwrap();
    // The only difference from an accepted vector is the rule under test: `open` must not stop on the
    // header and manifest disagreeing (§4.6 step 5) first.
    assert_eq!(header.transfer_id, s.unverified().transfer_id, "{}", v.name);
    let opened = open(&pad(&v.cbor()), &header, &device_b, now_of(v));
    match v.error() {
        // §4.6 step 5: the manifest and the header disagree, or a kind carries another kind's fields.
        "rejected" => assert_eq!(
            opened.map(|_| ()).map_err(Error::name),
            Err(v.error()),
            "{}",
            v.name
        ),
        // §4.8: the note itself is malformed.
        "bad-request" => {
            let m = opened.unwrap();
            v.check(
                Note::decode(m.unverified().note.as_deref().unwrap()),
                Note::encode,
            );
        }
        // §4.8: an unknown type is a well-formed note that is dropped and answered `unsupported` naming
        // the type (§7.3). §12 has no such error, so the vector's name is checked on the decoded note.
        "unsupported" => {
            let m = opened.unwrap();
            let note = Note::decode(m.unverified().note.as_deref().unwrap()).unwrap();
            assert!(
                matches!(note, Note::Unknown { ty: 3, .. }),
                "{}: {note:?}",
                v.name
            );
            let verified = m
                .clone()
                .verify_with(&VerifyCap::for_hf_crypto(), |_| true)
                .unwrap();
            let answer = unknown_answer(&verified).unwrap().unwrap();
            assert_eq!(answer.kind_or_type, 3, "{}", v.name);
        }
        other => panic!("{}: unhandled error {other}", v.name),
    }
}

#[test]
fn note_vectors() {
    for v in load("notes") {
        if v.cddl.as_deref() == Some("receive-prefs") {
            v.check(ReceivePrefs::decode(&v.cbor()), ReceivePrefs::encode);
        } else if v.accept() && v.outputs.get("head").is_some() {
            check_accepted(&v);
        } else if v.accept() {
            // No head to open: a note at its limit, or `receive-prefs` in a kind-2 manifest.
            check_manifest(&v);
        } else if v.inputs.get("header").is_some() {
            check_rejected(&v);
        } else {
            // A limit vector: the signed manifest is fine, the note is what the limit is on.
            let s = SignedManifest::decode(&v.cbor()).unwrap();
            v.check(
                Note::decode(s.unverified().note.as_deref().unwrap()),
                Note::encode,
            );
        }
    }
}
