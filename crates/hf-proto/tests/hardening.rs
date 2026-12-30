//! What a hostile encoder may try, one test each.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod support;

use hf_proto::Error;
use hf_proto::cbor::{Reader, write_head};
use hf_proto::common::{Signable, Signed, check_item};
use hf_proto::envelope::chunk::ObjectHeader;
use hf_proto::envelope::header::{EnvelopeHeader, Head};
use hf_proto::envelope::manifest::{FileEntry, Manifest, SignedManifest, open};
use support::{Vector, load};

/// `header-kind1` with `extra` appended to its map: the entries go after key 6, so their keys must be > 6.
fn header_with(extra: &[u8]) -> Vec<u8> {
    let v = load("envelope-header");
    let mut bytes = v.iter().find(|v| v.name == "header-kind1").unwrap().cbor();
    assert_eq!(bytes[0], 0xa6);
    bytes[0] = 0xa7;
    bytes.extend_from_slice(extra);
    bytes
}

#[test]
fn empty_crit_is_rejected() {
    let mut bytes = header_with(&[]);
    bytes[0] = 0xa7;
    bytes.splice(1..1, [0x00, 0x80]);
    assert_eq!(EnvelopeHeader::decode(&bytes), Err(Error::BadRequest));
    bytes[2] = 0x81;
    bytes.insert(3, 0x02);
    assert!(EnvelopeHeader::decode(&bytes).is_ok());
}

#[test]
fn only_false_true_and_null_are_accepted() {
    for ok in [[0xf4], [0xf5], [0xf6]] {
        let bytes = header_with(&[&[0x18, 40][..], &ok].concat());
        assert_eq!(EnvelopeHeader::decode(&bytes).unwrap().encode(), bytes);
    }
    for bad in [
        &[0xf8, 0x18][..],
        &[0xf8, 0x1f],
        &[0xf8, 0x20],
        &[0xf8, 0xff],
        &[0xe0],
        &[0xf7],
    ] {
        let bytes = header_with(&[&[0x18, 40][..], bad].concat());
        assert_eq!(
            EnvelopeHeader::decode(&bytes),
            Err(Error::BadRequest),
            "{bad:02x?}"
        );
        assert_eq!(check_item(bad), Err(Error::BadRequest), "{bad:02x?}");
    }
}

/// An accepted manifest vector with its header, recipient and clock.
struct Opened {
    signed: SignedManifest,
    header: EnvelopeHeader,
    now: u64,
}

fn opened(name: &str) -> Opened {
    let vectors = load("manifest");
    let v: &Vector = vectors.iter().find(|v| v.name == name).unwrap();
    Opened {
        signed: SignedManifest::decode(&v.cbor()).unwrap(),
        header: Head::decode(&v.output_hex("head")).unwrap().header,
        now: v.inputs["now"].as_u64().unwrap_or(1_797_120_000),
    }
}

impl Opened {
    /// `open` on the manifest changed by `change` and re-signed (with the same, now wrong, signature).
    fn open_with(&self, change: impl FnOnce(&mut Manifest)) -> Result<(), Error> {
        let mut m = self.signed.unverified().clone();
        change(&mut m);
        let plaintext = Signed::new(m.clone(), *self.signed.sig()).encode_padded();
        open(&plaintext, &self.header, &m.recipient, self.now).map(|_| ())
    }
}

#[test]
fn open_refuses_fields_of_the_other_kind() {
    let kind1 = opened("manifest-kind1");
    assert_eq!(kind1.open_with(|_| ()), Ok(()));
    assert_eq!(
        kind1.open_with(|m| m.control = Some(vec![0xa0])),
        Err(Error::Rejected)
    );
    let kind2 = opened("manifest-kind2-ack");
    assert_eq!(kind2.open_with(|_| ()), Ok(()));
    let kind1_fields: [fn(&mut Manifest); 6] = [
        |m| m.folder_id = Some([1; 16]),
        |m| {
            let name = "a".to_owned();
            m.files = Some(vec![FileEntry {
                name: name.clone(),
                media_type: name,
                ..FileEntry::default()
            }]);
        },
        |m| m.chunk_size = Some(1 << 24),
        |m| m.chunks = Some(Vec::new()),
        |m| m.padded_size = Some(0),
        |m| m.note = Some(vec![0xa0]),
    ];
    for change in kind1_fields {
        assert_eq!(kind2.open_with(change), Err(Error::Rejected));
    }
    // An unknown kind passes, but key 13 must still match the header.
    assert_eq!(kind2.open_with(|m| m.kind = 4), Ok(()));
    assert_eq!(
        kind2.open_with(|m| {
            m.kind = 4;
            m.padded_size = Some(999);
        }),
        Err(Error::Rejected)
    );
}

#[test]
fn header_limits() {
    let kind1 = opened("manifest-kind1").header;
    let with = |padded_size, chunk_count| {
        EnvelopeHeader::decode(
            &EnvelopeHeader {
                padded_size,
                chunk_count,
                ..kind1.clone()
            }
            .encode(),
        )
    };
    assert!(with(0, 0).is_ok());
    assert!(with(1 << 24, 1).is_ok());
    assert!(with((1 << 24) + 1, 2).is_ok());
    assert!(with(16384 << 24, 16384).is_ok());
    for (p, n) in [
        (0, 1),
        (1, 0),
        ((16384 << 24) + 1, 16385),
        (u64::MAX, u64::MAX),
    ] {
        assert_eq!(with(p, n), Err(Error::BadRequest), "{p} {n}");
    }
    let object = |n| {
        ObjectHeader::decode(
            &ObjectHeader {
                transfer_id: [1; 16],
                n,
                length: 0,
                ..ObjectHeader::default()
            }
            .encode(),
        )
    };
    assert!(object(16384).is_ok());
    assert_eq!(object(16385), Err(Error::BadRequest));
    assert_eq!(object(u64::MAX), Err(Error::BadRequest));
    let empty_age = Head {
        header: kind1,
        ..Head::default()
    };
    assert_eq!(Head::decode(&empty_age.encode()), Err(Error::BadRequest));
}

#[test]
fn bytes_to_sign_of_a_local_value_are_the_signed_bytes() {
    let value = opened("manifest-kind1").signed.unverified().clone();
    let local = Signed::new(value.clone(), [0; 64]);
    assert_eq!(local.signed_bytes(), value.bytes_to_sign());
}

#[test]
fn receiver_errors_are_indistinguishable() {
    let mut suite_2 = header_with(&[]);
    suite_2[0] = 0xa6;
    let head = |header: &[u8]| [&[0xa2, 0x01][..], header, &[0x02, 0x41, 0x00]].concat();
    let suite_2 = head(&[&[0xa6, 0x01, 0x02][..], &suite_2[3..]].concat());
    assert_eq!(Head::decode(&suite_2), Err(Error::UnsupportedVersion));
    assert_eq!(Head::receive(&suite_2), Err(Error::Rejected));
    assert_eq!(Head::receive(&[0xa0]), Err(Error::Rejected));
    let kind1 = opened("manifest-kind1");
    let plaintext = kind1.signed.encode_padded();
    let u = open(
        &plaintext,
        &kind1.header,
        &kind1.signed.unverified().recipient,
        kind1.now,
    )
    .unwrap();
    assert_eq!(
        u.verify_with(&hf_proto::common::VerifyCap::for_hf_crypto(), |_| false),
        Err(Error::Rejected)
    );
}

#[test]
fn unbalanced_leave_does_not_raise_the_depth_budget() {
    let mut nested = vec![0x81; 16];
    nested.push(0x80);
    let mut r = Reader::new(&nested);
    for _ in 0..8 {
        r.leave();
    }
    assert_eq!(r.skip(), Err(Error::BadRequest));
}

#[test]
fn embedding_stops_at_4() {
    let bytes = [0x80];
    let mut r = Reader::new(&bytes);
    for _ in 0..4 {
        r = r.embedded(&bytes).unwrap();
    }
    assert!(r.embedded(&bytes).is_err());
}

type Accepts = fn(&[u8]) -> bool;

#[test]
fn every_truncation_and_any_trailing_byte_is_rejected() {
    let decoders: [(&str, Accepts); 3] = [
        ("envelope-header", |b| EnvelopeHeader::decode(b).is_ok()),
        ("manifest", |b| SignedManifest::decode(b).is_ok()),
        ("chunks", |b| ObjectHeader::decode(b).is_ok()),
    ];
    for (family, decode) in decoders {
        for v in load(family)
            .iter()
            .filter(|v| v.accept() && v.cbor.is_some())
        {
            let bytes = v.cbor();
            if !decode(&bytes) {
                continue; // pull-request and pull-done in "chunks"
            }
            for end in 0..bytes.len() {
                assert!(!decode(&bytes[..end]), "{} cut at {end}", v.name);
            }
            assert!(!decode(&[&bytes[..], &[0]].concat()), "{}", v.name);
        }
    }
}

#[test]
fn non_shortest_heads_of_every_major_type_are_rejected() {
    for major in [0u8, 2, 3, 4, 5] {
        for (ai, width) in [(24u8, 1usize), (25, 2), (26, 4), (27, 8)] {
            // The value 0, written with a longer head than needed.
            let mut bytes = vec![(major << 5) | ai];
            bytes.extend(std::iter::repeat_n(0, width));
            assert_eq!(check_item(&bytes), Err(Error::BadRequest), "{bytes:02x?}");
        }
        for reserved in 28..=31 {
            assert_eq!(
                check_item(&[(major << 5) | reserved]),
                Err(Error::BadRequest)
            );
        }
    }
    let mut shortest = Vec::new();
    write_head(&mut shortest, 0, 0xff);
    assert_eq!(check_item(&shortest), Ok(()));
}
