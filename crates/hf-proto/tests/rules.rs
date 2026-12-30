//! The rules of wire.md §2.2 and §13 beyond what the vectors cover.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use hf_proto::Error;
use hf_proto::cbor::{write_array_head, write_bytes, write_head, write_map_head, write_uint};
use hf_proto::common::{Ext, check_item};
use hf_proto::envelope::chunk::ObjectHeader;
use hf_proto::envelope::header::EnvelopeHeader;
use hf_proto::envelope::manifest::{Manifest, SignedManifest};

fn header() -> EnvelopeHeader {
    EnvelopeHeader {
        transfer_id: [7; 16],
        padded_size: 320,
        prekey_created: 1_796_947_200,
        chunk_count: 1,
        sender_tag: [9; 32],
        ..EnvelopeHeader::default()
    }
}

/// `header()` with extra entries appended to its map, encoded by hand.
fn header_with(extra: &[(u64, &[u8])]) -> Vec<u8> {
    let h = header();
    let mut out = Vec::new();
    write_map_head(&mut out, 6 + extra.len());
    write_uint(&mut out, 1);
    write_uint(&mut out, 1);
    write_uint(&mut out, 2);
    write_bytes(&mut out, &h.transfer_id);
    for (k, v) in [
        (3, h.padded_size),
        (4, h.prekey_created),
        (5, h.chunk_count),
    ] {
        write_uint(&mut out, k);
        write_uint(&mut out, v);
    }
    write_uint(&mut out, 6);
    write_bytes(&mut out, &h.sender_tag);
    for (k, v) in extra {
        write_uint(&mut out, *k);
        out.extend_from_slice(v);
    }
    out
}

#[test]
fn unknown_noncritical_key_is_ignored_and_kept() {
    let bytes = header_with(&[(40, &[0x82, 0x01, 0x61, b'x'])]);
    let h = EnvelopeHeader::decode(&bytes).unwrap();
    assert_eq!(
        EnvelopeHeader {
            ext: Ext::default(),
            ..h.clone()
        },
        header()
    );
    assert_eq!(h.encode(), bytes);
}

#[test]
fn unknown_critical_key_is_rejected() {
    // crit = [40] must come first: keys are sorted.
    let mut bytes = vec![0xa8, 0x00, 0x81, 0x18, 40];
    bytes.extend_from_slice(&header_with(&[(40, &[0x01])])[1..]);
    assert_eq!(EnvelopeHeader::decode(&bytes), Err(Error::CriticalUnknown));
}

#[test]
fn reserved_key_7_is_rejected() {
    assert_eq!(
        EnvelopeHeader::decode(&header_with(&[(7, &[0x00])])),
        Err(Error::BadRequest)
    );
}

#[test]
fn rules_apply_inside_ignored_values() {
    // A float inside an unknown key.
    let float = header_with(&[(40, &[0xf9, 0x45, 0x00])]);
    assert_eq!(EnvelopeHeader::decode(&float), Err(Error::BadRequest));
    // Unsorted keys inside an unknown map.
    let unsorted = header_with(&[(40, &[0xa2, 0x02, 0x00, 0x01, 0x00])]);
    assert_eq!(EnvelopeHeader::decode(&unsorted), Err(Error::BadRequest));
}

#[test]
fn nesting_deeper_than_16_is_rejected() {
    let nested = |levels: usize| {
        let mut v = vec![0x81; levels - 1];
        v.push(0x80);
        v
    };
    // The header map is level 1, so 15 nested arrays fit and 16 do not.
    assert!(EnvelopeHeader::decode(&header_with(&[(40, &nested(15))])).is_ok());
    assert_eq!(
        EnvelopeHeader::decode(&header_with(&[(40, &nested(16))])),
        Err(Error::BadRequest)
    );
    assert!(check_item(&nested(16)).is_ok());
    assert_eq!(check_item(&nested(17)), Err(Error::BadRequest));
}

#[test]
fn key_0_in_a_map_without_crit_is_an_unknown_key() {
    let bytes = [
        &[0xa4, 0x00, 0x81, 0x18, 99, 0x01, 0x50][..],
        &[1; 16],
        &[0x02, 0x00, 0x03, 0x01],
    ]
    .concat();
    let h = ObjectHeader::decode(&bytes).unwrap();
    assert_eq!(h.ext.unknown(), [(0, vec![0x81, 0x18, 99])]);
    assert_eq!(h.encode(), bytes);
}

/// A manifest map whose key 12 declares `count` chunk hashes but carries none.
fn forged_chunks(count: u64) -> Vec<u8> {
    let mut out = Vec::new();
    write_map_head(&mut out, 1);
    write_uint(&mut out, 12);
    write_head(&mut out, 4, count);
    out
}

#[test]
fn forged_lengths_are_rejected_before_allocating() {
    // Allocating for any of these counts or lengths (up to 2^64 - 1 elements of 32 bytes) would abort the
    // test process; each is refused from its head alone.
    for count in [16384, 16385, u64::from(u32::MAX), u64::MAX] {
        assert_eq!(
            Manifest::decode(&forged_chunks(count)),
            Err(Error::BadRequest),
            "{count}"
        );
    }
    let mut files = vec![0xa1, 0x0a, 0x81, 0xa1, 0x01];
    write_head(&mut files, 3, u64::MAX);
    assert_eq!(Manifest::decode(&files), Err(Error::BadRequest));
    let mut body = vec![0x82];
    write_head(&mut body, 2, 1 << 62);
    assert_eq!(SignedManifest::decode(&body), Err(Error::BadRequest));
    let mut map = Vec::new();
    write_head(&mut map, 5, u64::MAX);
    assert_eq!(check_item(&map), Err(Error::BadRequest));
}

#[test]
fn crit_with_more_than_16_keys_is_rejected() {
    let with_crit = |n: usize| {
        let mut out = vec![0xa7, 0x00];
        write_array_head(&mut out, n);
        out.extend(std::iter::repeat_n(0x01, n));
        out.extend_from_slice(&header_with(&[])[1..]);
        out
    };
    assert!(EnvelopeHeader::decode(&with_crit(16)).is_ok());
    assert_eq!(
        EnvelopeHeader::decode(&with_crit(17)),
        Err(Error::BadRequest)
    );
}
