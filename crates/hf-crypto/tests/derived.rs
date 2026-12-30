//! Derived identifiers, tokens, tags, MACs and hashes of the vectors that other tests leave to
//! `hf-crypto`: `common.json` ids and tokens, the sender tag of `envelope-header.json`,
//! the pairing commitment, and the manifest and chunk hashes.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod support;

use hf_crypto::kdf::{self, MacKey, Tag};
use hf_crypto::pairing;
use hf_crypto::tags;
use hf_crypto::{ids, verify};
use hf_proto::envelope::manifest::SignedManifest;
use hf_proto::pairing::base64url;
use support::{arr, find, unhex};

#[test]
fn ids_and_tokens() {
    let v = find("common", "device-id");
    let id = ids::device_id(&arr(&v["inputs"]["identity_pk"]));
    assert_eq!(id.to_vec(), unhex(&v["outputs"]["device_id"]));

    let v = find("common", "mailbox-id");
    let id = ids::mailbox_id(&arr(&v["inputs"]["mailbox_pk"]));
    assert_eq!(id.to_vec(), unhex(&v["outputs"]["mailbox_id"]));
    assert_eq!(hex::encode(id), v["outputs"]["path_form"]);

    let v = find("common", "relay-token");
    let relay = ids::relay_token(&arr(&v["inputs"]["send_token"]));
    assert_eq!(relay.to_vec(), unhex(&v["outputs"]["relay_token"]));
    assert_eq!(base64url(&relay), v["outputs"]["hf_token_header"]);
    assert_eq!(
        ids::token_hash(&relay).to_vec(),
        unhex(&v["outputs"]["token_hash"])
    );
}

#[test]
fn sender_tags() {
    let v = find("envelope-header", "header-kind1");
    let token = arr(&v["inputs"]["send_token"]);
    let transfer = arr(&v["inputs"]["transfer_id"]);
    let key = MacKey::derive(kdf::SENDER_TAG, &token);
    assert_eq!(
        key.as_bytes().to_vec(),
        unhex(&v["outputs"]["sender_tag_key"])
    );
    let tag = tags::sender_tag(&token, &transfer);
    assert!(tag == Tag::from_bytes(arr(&v["outputs"]["sender_tag"])));
    let header = hf_proto::envelope::header::EnvelopeHeader::decode(&support::cbor(&v)).unwrap();
    assert!(tag == Tag::from_bytes(header.sender_tag));
}

#[test]
fn commitment_keeps_the_top_bit() {
    let v = find("pairing", "pair-commitment-top-bit");
    let key: [u8; 32] = arr(&v["inputs"]["joiner_static_public_key"]);
    let c = pairing::commitment(&key);
    assert_eq!(c.to_vec(), unhex(&v["outputs"]["commitment"]));
    let mut cleared = key;
    cleared[31] &= 0x7f;
    assert_eq!(
        pairing::commitment(&cleared).to_vec(),
        unhex(&v["outputs"]["not_the_commitment"])
    );
}

#[test]
fn manifest_and_chunk_hashes() {
    for (file, name) in [
        ("manifest", "manifest-kind1"),
        ("resend", "resent-manifest"),
    ] {
        let v = find(file, name);
        let m = SignedManifest::decode(&support::cbor(&v)).unwrap();
        assert_eq!(
            kdf::signed_hash(&m).to_vec(),
            unhex(&v["outputs"]["manifest_hash"]),
            "{name}"
        );
        assert!(verify::manifest(m).is_ok(), "{name}");
    }
    let v = find("chunks", "body-and-chunk");
    let object = unhex(&v["outputs"]["chunk_object_1"]);
    assert_eq!(
        kdf::hash(&object).to_vec(),
        unhex(&v["outputs"]["chunk_hash_1"])
    );
    let files = v["inputs"]["files"].as_array().unwrap();
    for (f, h) in files
        .iter()
        .zip(v["outputs"]["file_hashes"].as_array().unwrap())
    {
        assert_eq!(kdf::hash(&unhex(f)).to_vec(), unhex(h));
    }
    let v = find("chunks", "chunk-hash-mismatch");
    let got = kdf::hash(&unhex(&v["inputs"]["chunk_object"]));
    assert_ne!(got, arr::<32>(&v["inputs"]["expected_hash"]));
}
