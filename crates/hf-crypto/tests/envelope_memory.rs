//! A 1 GiB transfer streams through [`Sealer`] and [`Opener`] in constant memory (ignored
//! by default: run in release, see the test).

#![allow(clippy::unwrap_used, clippy::cast_possible_truncation, missing_docs)]

use std::io::{Read, Seek, SeekFrom, Write};

use hf_crypto::Error;
use hf_crypto::envelope::{ChunkSink, FileMeta, Opener, PrekeySecret, Seal, Sealer, TagKey};
use hf_crypto::ids::device_id;
use hf_crypto::keys::{IdentityKey, Signer};
use hf_crypto::verify;
use hf_proto::common::Verified;
use hf_proto::envelope::header::Head;
use hf_proto::identity::prekey::Prekey;
use hf_proto::limits::CHUNK_OBJECT_MAX;

const NOW: u64 = 1_797_120_000;
const TOKEN: [u8; 16] = [7; 16];
const SIZE: u64 = 1 << 30;

/// Kibibytes of a field of `/proc/self/status` (`VmRSS`, `VmHWM`).
fn proc_kib(field: &str) -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|l| l.starts_with(field)).unwrap();
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

/// Hashes the file bytes; no chunk is aborted in this test.
struct Hashing(blake3::Hasher);

impl ChunkSink for Hashing {
    fn write(&mut self, _: usize, data: &[u8]) -> Result<(), Error> {
        self.0.update(data);
        Ok(())
    }

    fn commit(&mut self) -> Result<(), Error> {
        Ok(())
    }

    fn abort(&mut self) {}
}

/// A file in the temporary directory, removed when the test ends.
fn tempfile() -> std::fs::File {
    let path = std::env::temp_dir().join(format!("hf-envelope-{}", std::process::id()));
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap();
    std::fs::remove_file(&path).unwrap();
    file
}

/// Alice, Bob, Bob's prekey secret and his signed prekey.
fn parties() -> (IdentityKey, IdentityKey, PrekeySecret, Verified<Prekey>) {
    let (alice, bob) = (
        IdentityKey::generate().unwrap(),
        IdentityKey::generate().unwrap(),
    );
    let secret = PrekeySecret::generate();
    let p = Prekey {
        identity: bob.public(),
        created: NOW - 3600,
        recipient: secret.recipient(),
        ..Prekey::default()
    };
    let prekey = verify::prekey(bob.sign(p), NOW).unwrap();
    (alice, bob, secret, prekey)
}

/// Seals 1 GiB to a spool file and opens it again, asserting the peak RSS of both at 8 MiB above the
/// caller's buffers (a 1 MiB write and one chunk object, allocated before the baseline). Linux only:
/// `cargo test --release -p hf-crypto --test envelope_memory -- --ignored`.
#[test]
#[ignore = "1 GiB; run in release"]
fn one_gib() {
    let (alice, bob, secret, prekey) = parties();
    let seal = Seal {
        key: &alice,
        to: &prekey,
        tag_key: TagKey::Token(TOKEN),
        created: NOW,
        expires: NOW + 86_400,
    };
    let file = FileMeta {
        name: "big".into(),
        size: SIZE,
        media_type: "application/octet-stream".into(),
        modified: NOW,
    };
    let mut spool = tempfile();
    let mut lengths: Vec<usize> = Vec::new();
    let piece: Vec<u8> = (0..1 << 20).map(|i: u32| (i % 253) as u8).collect();
    let mut object = vec![1u8; CHUNK_OBJECT_MAX as usize];
    let base = proc_kib("VmRSS:");

    let mut sealer = Sealer::files(seal, vec![file], None).unwrap();
    let mut sink = |i: u64, o: &[u8]| {
        spool.write_all(o).unwrap();
        lengths.resize(lengths.len().max(i as usize), 0);
        lengths[i as usize - 1] += o.len();
        Ok(())
    };
    for _ in 0..SIZE >> 20 {
        sealer.write(&piece, &mut sink).unwrap();
    }
    let head = Head::receive(&sealer.finish(&mut sink).unwrap().head).unwrap();

    spool.seek(SeekFrom::Start(0)).unwrap();
    let alice_pk = alice.public();
    let mut opener = Opener::open(&head, &secret, &device_id(&bob.public()), NOW, |m| {
        (m.sender == alice_pk).then_some(TagKey::Token(TOKEN))
    })
    .unwrap();
    let mut out = Hashing(blake3::Hasher::new());
    for (i, len) in lengths.iter().enumerate() {
        spool.read_exact(&mut object[..*len]).unwrap();
        opener
            .chunk(i as u64 + 1, &object[..*len], &mut out)
            .unwrap();
    }
    opener.finish().unwrap();
    let peak = proc_kib("VmHWM:").saturating_sub(base);

    let mut expect = blake3::Hasher::new();
    for _ in 0..SIZE >> 20 {
        expect.update(&piece);
    }
    assert_eq!(out.0.finalize(), expect.finalize());
    assert!(
        peak <= 8 * 1024,
        "peak RSS above the caller's buffers: {peak} KiB"
    );
}
