//! Every vector of the envelope families in `spec/vectors/`: accepted items round-trip byte for byte,
//! rejected ones fail with the expected error.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod support;

use hf_proto::Error;
use hf_proto::cbor::{Reader, decode_all, write_uint};
use hf_proto::common::{Signable, Verified, check_item};
use hf_proto::envelope::chunk::{ObjectHeader, PullDone, PullRequest, chunk_count, chunk_len};
use hf_proto::envelope::header::{EnvelopeHeader, Head};
use hf_proto::envelope::manifest::{Manifest, SignedManifest, open};
use hf_proto::envelope::padme::padme;
use support::{Vector, load};

/// Device id of identity B, the recipient of transfer 1 (`common.json`, `device-id`).
const DEVICE_B: &str = "e4a3552adea8aa62b8f3df029af4d06c";
/// The "now" of every vector unless `inputs.now` says otherwise.
const NOW: u64 = 1_797_120_000;

/// Vectors that need hashing, key derivation or age decryption: they belong to `hf-crypto`.
const CRYPTO_ONLY: [&str; 5] = [
    "device-id",
    "mailbox-id",
    "relay-token",
    "chunk-hash-mismatch",
    "chunk-plaintext-length",
];

fn check_framing(v: &Vector) -> bool {
    let bytes = v.cbor();
    match v.cddl.as_deref() {
        Some("object-header") => v.check(ObjectHeader::decode(&bytes), ObjectHeader::encode),
        Some("pull-done") => v.check(PullDone::decode(&bytes), PullDone::encode),
        Some("pull-request") => v.check(PullRequest::decode(&bytes), PullRequest::encode),
        _ => return false,
    }
    true
}

#[test]
fn common_vectors() {
    for v in load("common") {
        if CRYPTO_ONLY.contains(&v.name.as_str()) || check_framing(&v) {
            continue;
        }
        let bytes = v.cbor();
        match v.cddl.as_deref() {
            Some("time") => {
                let time = decode_all(&bytes, 16, Reader::time);
                v.check(time, |t| {
                    let mut out = Vec::new();
                    write_uint(&mut out, *t);
                    out
                });
            }
            // A message of a later family: only the generic rules of §2.1 apply here.
            Some(_) => v.check(check_item(&bytes).map(|()| bytes.clone()), Clone::clone),
            None => panic!("{}: unhandled vector", v.name),
        }
    }
}

#[test]
fn envelope_header_vectors() {
    for v in load("envelope-header") {
        let decoded = EnvelopeHeader::decode(&v.cbor());
        if v.name == "header-kind1" {
            let h = decoded.as_ref().unwrap();
            assert_eq!(h.transfer_id.to_vec(), v.input_hex("transfer_id"));
            assert_eq!(h.padded_size, v.input_u64("padded_size"));
            assert_eq!(h.prekey_created, v.input_u64("prekey_created"));
            assert_eq!(h.chunk_count, v.input_u64("chunk_count"));
            assert_eq!(h.sender_tag.to_vec(), v.output_hex("sender_tag"));
        }
        v.check(decoded, EnvelopeHeader::encode);
    }
}

fn now_of(v: &Vector) -> u64 {
    v.inputs["now"].as_u64().unwrap_or(NOW)
}

fn check_accepted_manifest(v: &Vector) {
    let signed = SignedManifest::decode(&v.cbor()).unwrap();
    assert_eq!(signed.encode(), v.cbor(), "{}", v.name);
    let sig = &v.outputs["signature"];
    if sig.is_object() {
        let hex_of = |k: &str| hex::decode(sig[k].as_str().unwrap()).unwrap();
        assert_eq!(
            signed.signed_bytes(),
            hex_of("signed_message"),
            "{}",
            v.name
        );
        assert_eq!(signed.body(), hex_of("body"));
        assert_eq!(signed.sig().to_vec(), hex_of("signature"));
        assert_eq!(sig["domain"], Manifest::DOMAIN);
        assert_eq!(
            signed.hash_input(),
            [hex_of("body"), hex_of("signature")].concat()
        );
    }
    let padded = v.output_hex("padded_plaintext");
    assert_eq!(signed.encode_padded(), padded, "{}", v.name);
    for part in &v.parts {
        let bytes = hex::decode(&part.cbor).unwrap();
        match part.cddl.as_str() {
            "manifest" => assert_eq!(Manifest::decode(&bytes).unwrap().encode(), bytes),
            "head" | "object-zero" => assert_eq!(Head::decode(&bytes).unwrap().encode(), bytes),
            _ => check_item(&bytes).unwrap(), // control maps: a later card
        }
    }
    let head = Head::decode(&v.output_hex("head")).unwrap();
    assert_eq!(head.encode().len() as u64, v.output_u64("head_length"));
    assert_eq!(head.manifest, v.output_hex("age_object"));
    let empty = Head {
        manifest: Vec::new(),
        ..head.clone()
    };
    assert_eq!(Head::decode(&empty.encode()), Err(Error::BadRequest)); // §4.1: key 2 MUST NOT be empty
    let opened = open(
        &padded,
        &head.header,
        &signed.unverified().recipient,
        now_of(v),
    )
    .unwrap();
    assert_eq!(
        opened
            .verify_with(&hf_proto::common::VerifyCap::for_hf_crypto(), |_| true)
            .map(Verified::into_signed),
        Ok(signed),
        "{}",
        v.name
    );
}

#[test]
fn manifest_vectors() {
    let vectors = load("manifest");
    let kind1 = vectors.iter().find(|v| v.name == "manifest-kind1").unwrap();
    let kind1_header = Head::decode(&kind1.output_hex("head")).unwrap().header;
    let device_b: [u8; 16] = hex::decode(DEVICE_B).unwrap().try_into().unwrap();
    for v in &vectors {
        if v.accept() {
            check_accepted_manifest(v);
            continue;
        }
        let plaintext = if v.inputs.get("plaintext").is_some() {
            v.input_hex("plaintext")
        } else {
            pad(&v.cbor())
        };
        let header = match v.inputs.get("header") {
            Some(_) => EnvelopeHeader::decode(&v.input_hex("header")).unwrap(),
            None => kind1_header.clone(),
        };
        let result = open(&plaintext, &header, &device_b, now_of(v))
            .and_then(|u| u.verify_with(&hf_proto::common::VerifyCap::for_hf_crypto(), |_| true));
        v.check(result, |s| s.signed().encode());
    }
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

#[test]
fn chunks_vectors() {
    for v in load("chunks") {
        if CRYPTO_ONLY.contains(&v.name.as_str()) || (v.cbor.is_some() && check_framing(&v)) {
            continue;
        }
        if v.name == "body-and-chunk" {
            let files: Vec<Vec<u8>> = v.inputs["files"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| hex::decode(f.as_str().unwrap()).unwrap())
                .collect();
            let mut body = files.concat();
            let padded = padme(body.len() as u64).unwrap();
            body.resize(usize::try_from(padded).unwrap(), 0);
            assert_eq!(body, v.output_hex("body_plaintext"));
            assert_eq!(chunk_count(padded), Ok(1));
            assert_eq!(v.input_u64("chunk_size"), hf_proto::limits::CHUNK_SIZE);
            continue;
        }
        let padded = v.input_u64("padded_size");
        let count = chunk_count(padded);
        if !v.accept() {
            assert_eq!(count.map_err(Error::name), Err(v.error()), "{}", v.name);
            continue;
        }
        let count = count.unwrap();
        assert_eq!(count, v.output_u64("chunk_count"), "{}", v.name);
        let last = if count == 0 {
            0
        } else {
            chunk_len(padded, count).unwrap()
        };
        assert_eq!(last, v.output_u64("last_chunk_length"), "{}", v.name);
        assert_eq!(chunk_len(padded, count + 1), None);
    }
}

#[test]
fn padme_vectors() {
    for v in load("padme") {
        let padded = padme(v.input_u64("length"));
        assert_eq!(padded, Some(v.output_u64("padded")), "{}", v.name);
    }
}
