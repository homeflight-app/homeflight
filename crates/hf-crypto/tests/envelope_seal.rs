//! Envelopes sealed with [`Sealer`], [`ResendSealer`] and [`seal_control`] open with [`Opener`] to the
//! same files, and `rage` decrypts what the sealer writes (ignored by default, see the test). The 1 GiB
//! transfer is in `envelope_memory.rs`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::cast_possible_truncation,
    missing_docs
)]

use hf_crypto::Error;
use hf_crypto::envelope::{
    ChunkSink, FileMeta, Opener, PrekeySecret, ResendSealer, Seal, Sealer, TagKey, seal_control,
};
use hf_crypto::ids::device_id;
use hf_crypto::keys::{IdentityKey, Signer};
use hf_crypto::verify;
use hf_proto::common::Verified;
use hf_proto::envelope::header::Head;
use hf_proto::envelope::manifest::{Manifest, SignedManifest};
use hf_proto::identity::prekey::Prekey;
use hf_proto::limits::CHUNK_SIZE;

const NOW: u64 = 1_797_120_000;
const TOKEN: [u8; 16] = [7; 16];

struct Pair {
    alice: IdentityKey,
    bob: IdentityKey,
    secret: PrekeySecret,
    prekey: Verified<Prekey>,
}

fn prekey(bob: &IdentityKey, secret: &PrekeySecret, created: u64) -> Verified<Prekey> {
    let p = Prekey {
        identity: bob.public(),
        created,
        recipient: secret.recipient(),
        ..Prekey::default()
    };
    verify::prekey(bob.sign(p), NOW).unwrap()
}

fn pair() -> Pair {
    let bob = IdentityKey::generate().unwrap();
    let secret = PrekeySecret::generate();
    let prekey = prekey(&bob, &secret, NOW - 3600);
    Pair {
        alice: IdentityKey::generate().unwrap(),
        bob,
        secret,
        prekey,
    }
}

impl Pair {
    fn seal<'a>(&'a self, to: &'a Verified<Prekey>) -> Seal<'a> {
        Seal {
            key: &self.alice,
            to,
            tag_key: TagKey::Token(TOKEN),
            created: NOW,
            expires: NOW + 86_400,
        }
    }

    fn open<'k>(&self, head: &[u8], secret: &'k PrekeySecret) -> Result<Opener<'k>, Error> {
        let alice = self.alice.public();
        let head = Head::receive(head)?;
        Opener::open(&head, secret, &device_id(&self.bob.public()), NOW, |m| {
            (m.sender == alice).then_some(TagKey::Token(TOKEN))
        })
    }
}

fn meta(name: &str, size: usize) -> FileMeta {
    FileMeta {
        name: name.into(),
        size: size as u64,
        media_type: "application/octet-stream".into(),
        modified: NOW,
    }
}

/// Keeps each file's committed bytes.
#[derive(Default)]
struct Files {
    files: Vec<Vec<u8>>,
    pending: Vec<(usize, Vec<u8>)>,
}

impl ChunkSink for Files {
    fn write(&mut self, file: usize, data: &[u8]) -> Result<(), Error> {
        self.pending.push((file, data.to_vec()));
        Ok(())
    }

    fn commit(&mut self) -> Result<(), Error> {
        for (f, data) in self.pending.drain(..) {
            self.files.resize(self.files.len().max(f + 1), Vec::new());
            self.files[f].extend_from_slice(&data);
        }
        Ok(())
    }

    fn abort(&mut self) {
        self.pending.clear();
    }
}

fn receive(opener: &mut Opener<'_>, chunks: &[Vec<u8>]) -> Result<Vec<Vec<u8>>, Error> {
    let mut out = Files::default();
    for (i, object) in chunks.iter().enumerate() {
        opener.chunk(i as u64 + 1, object, &mut out)?;
    }
    Ok(out.files)
}

/// A sink keeping each chunk object, as the sealer streams it.
fn objects(chunks: &mut Vec<Vec<u8>>) -> impl FnMut(u64, &[u8]) -> Result<(), Error> + '_ {
    |i, bytes| {
        chunks.resize(chunks.len().max(i as usize), Vec::new());
        chunks[i as usize - 1].extend_from_slice(bytes);
        Ok(())
    }
}

fn sample() -> (Vec<FileMeta>, Vec<Vec<u8>>) {
    let big: Vec<u8> = (0..CHUNK_SIZE as usize + 1000)
        .map(|i| (i % 251) as u8)
        .collect();
    let contents = vec![b"hello\n".to_vec(), Vec::new(), big];
    let files = vec![
        meta("a.txt", 6),
        meta("empty", 0),
        meta("big.bin", contents[2].len()),
    ];
    (files, contents)
}

/// Milliseconds for seconds, as some phones give them, or a broken disk.
#[test]
fn a_file_with_an_absurd_date_is_sent_without_it() {
    let p = pair();
    for (modified, told) in [(NOW, NOW), (NOW * 1000, 0), (u64::MAX, 0)] {
        let file = FileMeta {
            modified,
            ..meta("a.txt", 6)
        };
        let mut sealer = Sealer::files(p.seal(&p.prekey), vec![file], None).unwrap();
        let mut chunks = Vec::new();
        let mut sink = objects(&mut chunks);
        sealer.write(b"hello\n", &mut sink).unwrap();
        let done = sealer.finish(&mut sink).unwrap();
        drop(sink);
        let mut opener = p.open(&done.head, &p.secret).unwrap();
        let files = opener.manifest().files.clone().unwrap();
        assert_eq!(files[0].modified, told);
        assert_eq!(receive(&mut opener, &chunks).unwrap(), [b"hello\n"]);
    }
}

#[test]
fn files_round_trip_in_two_chunks() {
    let p = pair();
    let (files, contents) = sample();
    let mut sealer = Sealer::files(p.seal(&p.prekey), files, Some([3; 16])).unwrap();
    let mut chunks = Vec::new();
    let mut sink = objects(&mut chunks);
    for piece in contents.concat().chunks(1_000_003) {
        sealer.write(piece, &mut sink).unwrap();
    }
    let sent = sealer.finish(&mut sink).unwrap();
    drop(sink);
    let head = sent.head;
    assert_eq!(chunks.len(), 2);
    assert_eq!(
        sent.manifest.unverified().chunks.as_ref().unwrap()[1],
        *blake3::hash(&chunks[1]).as_bytes()
    );

    let mut opener = p.open(&head, &p.secret).unwrap();
    let got = receive(&mut opener, &chunks).unwrap();
    assert_eq!(&got[0], &contents[0]);
    assert_eq!(&got[2], &contents[2]);
    let m = opener.finish().unwrap();
    assert_eq!(m.folder_id, Some([3; 16]));
    assert_eq!(
        m.files.as_ref().unwrap()[1].hash,
        *blake3::hash(b"").as_bytes()
    );

    let mut opener = p.open(&head, &p.secret).unwrap();
    let swapped = [chunks[1].clone(), chunks[0].clone()];
    assert_eq!(
        receive(&mut opener, &swapped),
        Err(Error::Rejected),
        "order"
    );
    assert_eq!(
        opener.finish().err(),
        Some(Error::Rejected),
        "missing chunks"
    );
}

#[test]
fn sealer_refuses_wrong_lengths_and_bad_files() {
    let p = pair();
    let mut none = |_: u64, _: &[u8]| Ok(());
    let mut sealer = Sealer::files(p.seal(&p.prekey), vec![meta("a", 3)], None).unwrap();
    assert_eq!(
        sealer.write(b"abcd", &mut none),
        Err(Error::BadRequest),
        "too long"
    );
    let mut sealer = Sealer::files(p.seal(&p.prekey), vec![meta("a", 3)], None).unwrap();
    sealer.write(b"ab", &mut none).unwrap();
    assert_eq!(
        sealer.finish(&mut none).err(),
        Some(Error::BadRequest),
        "too short"
    );
    let long = meta(&"n".repeat(256), 1);
    assert_eq!(
        Sealer::files(p.seal(&p.prekey), vec![long], None).err(),
        Some(Error::BadRequest)
    );
    assert_eq!(
        Sealer::files(p.seal(&p.prekey), Vec::new(), None).err(),
        Some(Error::BadRequest)
    );
}

#[test]
fn control_round_trip() {
    let p = pair();
    let head = seal_control(&p.seal(&p.prekey), vec![0xa1, 0x01, 0x02]).unwrap();
    let opener = p.open(&head.head, &p.secret).unwrap();
    assert_eq!(
        opener.finish().unwrap().control,
        Some(vec![0xa1, 0x01, 0x02])
    );
}

/// The transfer of `pair` that a resend starts from: one file "a" holding "hi", sealed to the first prekey.
fn first_send(p: &Pair) -> Manifest {
    let mut none = |_: u64, _: &[u8]| Ok(());
    let mut sealer = Sealer::files(p.seal(&p.prekey), vec![meta("a", 2)], None).unwrap();
    sealer.write(b"hi", &mut none).unwrap();
    sealer
        .finish(&mut none)
        .unwrap()
        .manifest
        .unverified()
        .clone()
}

#[test]
fn resend_to_a_newer_prekey() {
    let p = pair();
    let last = first_send(&p);
    let new_secret = PrekeySecret::generate();
    let new_prekey = prekey(&p.bob, &new_secret, NOW);
    let bob = p.bob.public();
    let stale = ResendSealer::new(p.seal(&p.prekey), &bob, &last, 1);
    assert_eq!(stale.err(), Some(Error::BadRequest), "prekey not later");
    let zero = ResendSealer::new(p.seal(&new_prekey), &bob, &last, 0);
    assert_eq!(zero.err(), Some(Error::BadRequest), "resend 0");
    let mut sealer = ResendSealer::new(p.seal(&new_prekey), &bob, &last, 1).unwrap();
    let mut chunks = Vec::new();
    let mut sink = objects(&mut chunks);
    sealer.write(b"hi", &mut sink).unwrap();
    let head = sealer.finish(&mut sink).unwrap().head;
    drop(sink);
    assert!(p.open(&head, &p.secret).is_err(), "old prekey");
    let mut opener = p.open(&head, &new_secret).unwrap();
    assert_eq!(receive(&mut opener, &chunks).unwrap(), vec![b"hi".to_vec()]);
    let m: Verified<Manifest> = opener.finish().unwrap();
    let tid = last.transfer_id;
    assert_eq!((m.transfer_id, m.resend, m.prekey_created), (tid, 1, NOW));
}

#[test]
fn resend_only_to_the_addressee_and_from_the_same_files() {
    let p = pair();
    let last = first_send(&p);
    // Carol asks for Bob's transfer with her own prekey.
    let carol = IdentityKey::generate().unwrap();
    let carol_prekey = prekey(&carol, &PrekeySecret::generate(), NOW);
    let got = ResendSealer::new(p.seal(&carol_prekey), &carol.public(), &last, 1);
    assert_eq!(got.err(), Some(Error::Rejected), "another identity");
    // Carol's request carrying Bob's newer prekey.
    let new_prekey = prekey(&p.bob, &PrekeySecret::generate(), NOW);
    let got = ResendSealer::new(p.seal(&new_prekey), &carol.public(), &last, 1);
    assert_eq!(
        got.err(),
        Some(Error::Rejected),
        "requester is not the addressee"
    );
    let mut none = |_: u64, _: &[u8]| Ok(());
    let mut sealer = ResendSealer::new(p.seal(&new_prekey), &p.bob.public(), &last, 1).unwrap();
    sealer.write(b"ho", &mut none).unwrap();
    assert_eq!(
        sealer.finish(&mut none).err(),
        Some(Error::BadRequest),
        "files changed"
    );
}

/// `rage` decrypts the manifest object and a chunk the sealer wrote. Set `RAGE` to the `rage` binary:
/// `RAGE=~/.cache/rage/bin/rage cargo test -p hf-crypto --test envelope_seal -- --ignored rage`.
#[test]
#[ignore = "needs the rage CLI in RAGE"]
fn rage_decrypts_what_the_sealer_writes() {
    let rage = std::env::var("RAGE").expect("RAGE");
    let p = pair();
    let mut chunks = Vec::new();
    let mut sink = objects(&mut chunks);
    let mut sealer = Sealer::files(p.seal(&p.prekey), vec![meta("a", 300)], None).unwrap();
    sealer.write(&[5; 300], &mut sink).unwrap();
    let head = Head::receive(&sealer.finish(&mut sink).unwrap().head).unwrap();
    drop(sink);
    let dir = std::env::temp_dir().join(format!("hf-rage-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let key = dir.join("key.txt");
    std::fs::write(
        &key,
        age::secrecy::ExposeSecret::expose_secret(&p.secret.to_secret()),
    )
    .unwrap();
    let run = |object: &[u8], name: &str| {
        let path = dir.join(name);
        std::fs::write(&path, object).unwrap();
        let out = std::process::Command::new(&rage)
            .arg("-d")
            .arg("-i")
            .arg(&key)
            .arg(&path)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        out.stdout
    };
    let manifest = SignedManifest::decode_padded(&run(&head.manifest, "manifest.age")).unwrap();
    assert_eq!(
        manifest.unverified().chunks.as_ref().unwrap()[0],
        *blake3::hash(&chunks[0]).as_bytes()
    );
    let mut body = vec![5; 300];
    body.resize(manifest.unverified().padded_size.unwrap() as usize, 0);
    assert_eq!(run(&chunks[0], "chunk-1.age"), body);
    std::fs::remove_dir_all(&dir).unwrap();
}
