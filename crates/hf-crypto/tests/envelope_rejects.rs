//! What [`Opener`] and the sealers refuse beyond the vectors: forged
//! manifests and chunks, oversized objects, sink errors, sealer misuse and times a receiver refuses.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::cast_possible_truncation,
    missing_docs
)]

use std::cell::Cell;
use std::str::FromStr;

use hf_crypto::Error;
use hf_crypto::envelope::{
    ChunkSink, FileMeta, Opener, PrekeySecret, Seal, Sealed, Sealer, TagKey, seal_control,
};
use hf_crypto::ids::device_id;
use hf_crypto::keys::{IdentityKey, Signer};
use hf_crypto::verify;
use hf_proto::common::Verified;
use hf_proto::envelope::header::Head;
use hf_proto::envelope::manifest::Manifest;
use hf_proto::identity::prekey::Prekey;
use hf_proto::limits::{CHUNK_OBJECT_MAX, CHUNK_SIZE, MANIFEST_PLAINTEXT_MAX};

const NOW: u64 = 1_797_120_000;
const DAY: u64 = 86_400;
const TOKEN: [u8; 16] = [7; 16];
const CAROL_TOKEN: [u8; 16] = [8; 16];

/// Alice and Carol send to Bob; Bob holds a token for each.
struct World {
    alice: IdentityKey,
    carol: IdentityKey,
    bob: IdentityKey,
    secret: PrekeySecret,
    prekey: Verified<Prekey>,
}

fn world() -> World {
    let bob = IdentityKey::generate().unwrap();
    let secret = PrekeySecret::generate();
    let p = Prekey {
        identity: bob.public(),
        created: NOW - 3600,
        recipient: secret.recipient(),
        ..Prekey::default()
    };
    World {
        alice: IdentityKey::generate().unwrap(),
        carol: IdentityKey::generate().unwrap(),
        prekey: verify::prekey(bob.sign(p), NOW).unwrap(),
        bob,
        secret,
    }
}

impl World {
    fn seal<'a>(&'a self, key: &'a IdentityKey, tag_key: TagKey) -> Seal<'a> {
        Seal {
            key,
            to: &self.prekey,
            tag_key,
            created: NOW,
            expires: NOW + DAY,
        }
    }

    /// Bob opens `head`: Alice and Carol by their tokens.
    fn open(&self, head: &[u8]) -> Result<Opener<'_>, Error> {
        let (alice, carol) = (self.alice.public(), self.carol.public());
        let head = Head::receive(head)?;
        Opener::open(
            &head,
            &self.secret,
            &device_id(&self.bob.public()),
            NOW,
            |m| match m.sender {
                s if s == alice => Some(TagKey::Token(TOKEN)),
                s if s == carol => Some(TagKey::Token(CAROL_TOKEN)),
                _ => None,
            },
        )
    }

    /// Alice sends one file `a` of 300 bytes of 5: a body of 304 bytes with 4 of padding, one chunk.
    fn send(&self) -> (Sealed, Vec<u8>) {
        let mut chunk = Vec::new();
        let mut sink = |_: u64, b: &[u8]| {
            chunk.extend_from_slice(b);
            Ok(())
        };
        let mut sealer = Sealer::files(
            self.seal(&self.alice, TagKey::Token(TOKEN)),
            vec![meta(300)],
            None,
        )
        .unwrap();
        sealer.write(&[5; 300], &mut sink).unwrap();
        let sent = sealer.finish(&mut sink).unwrap();
        (sent, chunk)
    }

    /// `m` signed by `signer` and sealed to Bob in a head with the header of `sealed`.
    fn reseal(&self, sealed: &Sealed, signer: &IdentityKey, m: Manifest) -> Vec<u8> {
        let header = Head::receive(&sealed.head).unwrap().header;
        Head {
            header,
            manifest: age_seal(&self.secret.recipient(), &signer.sign(m).encode_padded()),
            ..Head::default()
        }
        .encode()
    }
}

fn meta(size: u64) -> FileMeta {
    FileMeta {
        name: "a".into(),
        size,
        media_type: "application/octet-stream".into(),
        modified: NOW,
    }
}

fn age_seal(recipient: &str, plaintext: &[u8]) -> Vec<u8> {
    let to = age::pq::Recipient::from_str(recipient).unwrap();
    let mut object = Vec::new();
    let encryptor =
        age::Encryptor::with_recipients(std::iter::once(&to as &dyn age::Recipient)).unwrap();
    let mut w = encryptor.wrap_output(&mut object).unwrap();
    std::io::Write::write_all(&mut w, plaintext).unwrap();
    w.finish().unwrap();
    object
}

/// The body of [`World::send`] with `tail` in place of its padding.
fn body(tail: &[u8]) -> Vec<u8> {
    [&[5; 300][..], tail].concat()
}

/// Counts what is written, committed and aborted; fails every write when `fail` is set.
#[derive(Default)]
struct Out {
    written: usize,
    pending: usize,
    committed: usize,
    aborts: usize,
    fail: Option<Error>,
}

impl ChunkSink for Out {
    fn write(&mut self, _: usize, data: &[u8]) -> Result<(), Error> {
        if let Some(e) = self.fail {
            return Err(e);
        }
        self.written += data.len();
        self.pending += data.len();
        Ok(())
    }

    fn commit(&mut self) -> Result<(), Error> {
        self.committed += std::mem::take(&mut self.pending);
        Ok(())
    }

    fn abort(&mut self) {
        self.pending = 0;
        self.aborts += 1;
    }
}

/// The manifest of `sealed` with its chunk hash replaced by that of `chunk`.
fn pointing_at(sealed: &Sealed, chunk: &[u8]) -> Manifest {
    let mut m = sealed.manifest.unverified().clone();
    m.chunks = Some(vec![*blake3::hash(chunk).as_bytes()]);
    m
}

#[test]
fn chunks_with_bad_padding_wrong_prekey_or_extra_bytes_commit_nothing() {
    let w = world();
    let (sealed, good) = w.send();
    let other = PrekeySecret::generate().recipient();
    let cases = [
        (
            "padding not zero",
            age_seal(&w.secret.recipient(), &body(&[0, 0, 0, 1])),
        ),
        ("another prekey", age_seal(&other, &body(&[0; 4]))),
        (
            "one byte too long",
            age_seal(&w.secret.recipient(), &body(&[0; 5])),
        ),
    ];
    for (name, chunk) in cases {
        let head = w.reseal(&sealed, &w.alice, pointing_at(&sealed, &chunk));
        let mut opener = w.open(&head).unwrap();
        let mut out = Out::default();
        assert_eq!(
            opener.chunk(1, &chunk, &mut out),
            Err(Error::Rejected),
            "{name}"
        );
        assert_eq!((out.committed, out.aborts), (0, 1), "{name}");
        assert_eq!(opener.finish().err(), Some(Error::Rejected), "{name}");
    }
    // The genuine chunk under a re-signed manifest still opens: only the chunk was wrong above.
    let head = w.reseal(&sealed, &w.alice, pointing_at(&sealed, &good));
    let mut opener = w.open(&head).unwrap();
    opener.chunk(1, &good, &mut Out::default()).unwrap();
    opener.finish().unwrap();
}

#[test]
fn file_hash_that_does_not_match_fails_at_finish() {
    let w = world();
    let (sealed, chunk) = w.send();
    let mut m = sealed.manifest.unverified().clone();
    m.files.as_mut().unwrap()[0].hash[0] ^= 1;
    let mut opener = w.open(&w.reseal(&sealed, &w.alice, m)).unwrap();
    opener.chunk(1, &chunk, &mut Out::default()).unwrap();
    assert_eq!(opener.finish().err(), Some(Error::Rejected));
}

#[test]
fn forged_signature_and_another_relations_tag_are_rejected() {
    let w = world();
    let (sealed, _) = w.send();
    let mallory = IdentityKey::generate().unwrap();
    let forged = w.reseal(&sealed, &mallory, sealed.manifest.unverified().clone());
    assert_eq!(
        w.open(&forged).err(),
        Some(Error::Rejected),
        "sender A, signed by M"
    );
    // Carol signs validly but tags with Alice's token.
    let as_alice = seal_control(&w.seal(&w.carol, TagKey::Token(TOKEN)), vec![0xa0]).unwrap();
    assert_eq!(
        w.open(&as_alice.head).err(),
        Some(Error::Rejected),
        "tag of A"
    );
    let own = seal_control(&w.seal(&w.carol, TagKey::Token(CAROL_TOKEN)), vec![0xa0]).unwrap();
    assert!(w.open(&own.head).is_ok(), "her own tag");
}

#[test]
fn oversized_objects_are_refused_before_decrypting() {
    let w = world();
    let (sealed, chunk) = w.send();
    let mut head = Head::receive(&sealed.head).unwrap();
    let max = MANIFEST_PLAINTEXT_MAX + (CHUNK_OBJECT_MAX - CHUNK_SIZE);
    head.manifest.resize(max as usize + 1, 0);
    let asked = Cell::new(false);
    let got = Opener::open(&head, &w.secret, &device_id(&w.bob.public()), NOW, |_| {
        asked.set(true);
        None
    });
    assert_eq!(got.err(), Some(Error::Rejected));
    assert!(!asked.get(), "no manifest came out");

    let mut big = chunk;
    big.resize(CHUNK_OBJECT_MAX as usize + 1, 0);
    let mut opener = w
        .open(&w.reseal(&sealed, &w.alice, pointing_at(&sealed, &big)))
        .unwrap();
    let mut out = Out::default();
    assert_eq!(opener.chunk(1, &big, &mut out), Err(Error::Rejected));
    assert_eq!(out.written, 0, "nothing decrypted");
}

#[test]
fn sink_error_ends_the_transfer() {
    let w = world();
    let (sealed, chunk) = w.send();
    let mut opener = w.open(&sealed.head).unwrap();
    let mut failing = Out {
        fail: Some(Error::NotFound),
        ..Out::default()
    };
    assert_eq!(opener.chunk(1, &chunk, &mut failing), Err(Error::NotFound));
    assert_eq!(failing.aborts, 1);
    let mut out = Out::default();
    assert_eq!(
        opener.chunk(1, &chunk, &mut out),
        Err(Error::NotFound),
        "spent"
    );
    assert_eq!(out.written, 0);
    assert_eq!(opener.finish().err(), Some(Error::NotFound));
}

#[test]
fn sealer_is_spent_after_an_error() {
    let w = world();
    let mut none = |_: u64, _: &[u8]| Ok(());
    let seal = || w.seal(&w.alice, TagKey::Token(TOKEN));
    let mut sealer = Sealer::files(seal(), vec![meta(3)], None).unwrap();
    assert_eq!(
        sealer.write(b"abcd", &mut none),
        Err(Error::BadRequest),
        "too long"
    );
    assert_eq!(
        sealer.write(b"abc", &mut none),
        Err(Error::BadRequest),
        "spent"
    );
    assert_eq!(sealer.finish(&mut none).err(), Some(Error::BadRequest));

    let mut failing = |_: u64, _: &[u8]| Err(Error::NotFound);
    let mut sealer = Sealer::files(seal(), vec![meta(3)], None).unwrap();
    assert_eq!(sealer.write(b"a", &mut failing), Err(Error::NotFound));
    assert_eq!(
        sealer.write(b"bc", &mut none),
        Err(Error::NotFound),
        "spent"
    );
    assert_eq!(sealer.finish(&mut none).err(), Some(Error::NotFound));
}

#[test]
fn sealer_refuses_times_a_receiver_refuses() {
    let w = world();
    let prekey_end = w.prekey.created + 14 * DAY;
    let cases = [
        ("created after expires", NOW, NOW - 1),
        ("wait over 7 days", NOW, NOW + 7 * DAY + 1),
        (
            "past the prekey's 14 days",
            prekey_end - DAY,
            prekey_end + 1,
        ),
    ];
    for (name, created, expires) in cases {
        let seal = || Seal {
            created,
            expires,
            ..w.seal(&w.alice, TagKey::Token(TOKEN))
        };
        let files = Sealer::files(seal(), vec![meta(1)], None).err();
        assert_eq!(files, Some(Error::BadRequest), "{name}");
        assert_eq!(
            seal_control(&seal(), vec![0xa0]).err(),
            Some(Error::BadRequest),
            "{name}"
        );
    }
    let longest = Seal {
        expires: NOW + 7 * DAY,
        ..w.seal(&w.alice, TagKey::Token(TOKEN))
    };
    assert!(seal_control(&longest, vec![0xa0]).is_ok(), "7 days exactly");
}
