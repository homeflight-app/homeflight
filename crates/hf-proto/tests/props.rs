//! Property tests: every input a typed decoder accepts re-encodes to the same bytes and is a well-formed
//! item; decoded values round-trip; the rules of §2.1 hold inside skipped values.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod support;

use hf_proto::common::{Signed, check_item};
use hf_proto::envelope::chunk::{ObjectHeader, PullDone, PullRequest, chunk_count};
use hf_proto::envelope::header::{EnvelopeHeader, Head};
use hf_proto::envelope::manifest::{Manifest, SignedManifest};
use hf_proto::limits::{CHUNK_OBJECT_MAX, CHUNKS_PER_TRANSFER, HEAD_MAX};
use proptest::prelude::*;
use std::sync::LazyLock;
use support::load;

/// The encoded items of every accept vector of the envelope families, and their embedded parts.
static SEEDS: LazyLock<Vec<Vec<u8>>> = LazyLock::new(seeds);

fn seeds() -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    for family in ["common", "envelope-header", "manifest", "chunks"] {
        for v in load(family).iter().filter(|v| v.accept()) {
            out.extend(v.cbor.as_ref().map(|_| v.cbor()));
            out.extend(v.parts.iter().map(|p| hex::decode(&p.cbor).unwrap()));
            if let Some(head) = v.outputs.get("head") {
                out.push(hex::decode(head.as_str().unwrap()).unwrap());
                out.push(hex::decode(v.outputs["padded_plaintext"].as_str().unwrap()).unwrap());
            }
        }
    }
    out
}

/// Applies `(position, byte, operation)` edits: flip a bit, overwrite, insert, delete, or cut.
fn mutate(mut bytes: Vec<u8>, edits: &[(usize, u8, u8)]) -> Vec<u8> {
    for &(at, byte, op) in edits {
        if bytes.is_empty() {
            bytes.push(byte);
            continue;
        }
        let i = at % bytes.len();
        match op % 5 {
            0 => bytes[i] ^= 1 << (byte % 8),
            1 => bytes[i] = byte,
            2 => bytes.insert(i, byte),
            3 => drop(bytes.remove(i)),
            _ => bytes.truncate(i),
        }
    }
    bytes
}

/// `decode(x).encode() == x` and `check_item(x)` for every typed decoder that accepts `x`.
fn check_all(x: &[u8]) -> Result<(), TestCaseError> {
    let round_trips: [(&str, Option<Vec<u8>>); 7] = [
        ("header", EnvelopeHeader::decode(x).ok().map(|v| v.encode())),
        ("head", Head::decode(x).ok().map(|v| v.encode())),
        ("object", ObjectHeader::decode(x).ok().map(|v| v.encode())),
        (
            "pull-request",
            PullRequest::decode(x).ok().map(|v| v.encode()),
        ),
        ("pull-done", PullDone::decode(x).ok().map(|v| v.encode())),
        ("manifest", Manifest::decode(x).ok().map(|v| v.encode())),
        ("signed", SignedManifest::decode(x).ok().map(|v| v.encode())),
    ];
    for (name, encoded) in round_trips {
        if let Some(encoded) = encoded {
            prop_assert_eq!(&encoded[..], x, "{} does not round-trip", name);
            prop_assert!(check_item(x).is_ok(), "{} accepted a malformed item", name);
        }
    }
    if let Ok(s) = SignedManifest::decode_padded(x) {
        prop_assert_eq!(&s.encode_padded()[..], x);
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2048))]

    #[test]
    fn mutated_vectors_round_trip_when_accepted(
        seed in any::<prop::sample::Index>(),
        edits in prop::collection::vec((any::<usize>(), any::<u8>(), any::<u8>()), 0..6),
    ) {
        let x = mutate(seed.get(&SEEDS).clone(), &edits);
        check_all(&x)?;
    }

    #[test]
    fn random_bytes_round_trip_when_accepted(x in prop::collection::vec(any::<u8>(), 0..64)) {
        check_all(&x)?;
    }
}

prop_compose! {
    fn header()(
        transfer_id in any::<[u8; 16]>(),
        padded_size in 0..=16384u64 << 24,
        prekey_created in 0..1u64 << 40,
        sender_tag in any::<[u8; 32]>(),
    ) -> EnvelopeHeader {
        let chunk_count = chunk_count(padded_size).unwrap();
        EnvelopeHeader { transfer_id, padded_size, prekey_created, chunk_count, sender_tag, ..Default::default() }
    }
}

/// §13 "Head" (object 0: 4 MiB) and "Chunk object" (objects 1..=16384, `CHUNKS_PER_TRANSFER`: 16 MiB + 16 KiB).
fn object_n_and_length() -> impl Strategy<Value = (u64, u64)> {
    prop_oneof![
        (Just(0u64), 0..=HEAD_MAX),
        (1..=CHUNKS_PER_TRANSFER, 0..=CHUNK_OBJECT_MAX),
    ]
}

proptest! {
    #[test]
    fn headers_round_trip(h in header(), manifest in prop::collection::vec(any::<u8>(), 1..64)) {
        prop_assert_eq!(EnvelopeHeader::decode(&h.encode()), Ok(h.clone()));
        let head = Head { header: h, manifest, ..Head::default() };
        prop_assert_eq!(Head::decode(&head.encode()), Ok(head));
    }

    #[test]
    fn object_headers_round_trip(transfer_id in any::<[u8; 16]>(), (n, length) in object_n_and_length()) {
        let h = ObjectHeader { transfer_id, n, length, ..ObjectHeader::default() };
        prop_assert_eq!(ObjectHeader::decode(&h.encode()), Ok(h));
    }

    #[test]
    fn signed_body_is_kept_as_received(sig in any::<[u8; 64]>(), resend in any::<u64>()) {
        let m = Manifest { kind: 2, resend, control: Some(vec![0xa0]), ..Manifest::default() };
        let signed = Signed::new(m, sig);
        prop_assert_eq!(SignedManifest::decode(&signed.encode()), Ok(signed));
    }

    /// §2.1 rule 3: an unknown key's value is accepted only if it is a well-formed item, and kept verbatim.
    #[test]
    fn unknown_values_obey_the_encoding_rules(h in header(), value in prop::collection::vec(any::<u8>(), 1..24)) {
        let mut bytes = h.encode();
        bytes[0] += 1;
        bytes.extend_from_slice(&[0x18, 40]);
        bytes.extend_from_slice(&value);
        if let Ok(decoded) = EnvelopeHeader::decode(&bytes) {
            prop_assert_eq!(check_item(&value), Ok(()));
            prop_assert_eq!(decoded.ext.unknown(), &[(40, value)][..]);
        } else {
            // Only a malformed value (or, practically never in random bytes, one nested 16 deep) is refused.
            prop_assert!(check_item(&value).is_err());
        }
    }
}
