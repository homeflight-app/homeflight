//! Continuing a kind-1 transfer from the chunks already on disk: [`Opener::restore`] and
//! [`Opener::committed`] (wire.md §4.6 step 10).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::cast_possible_truncation,
    missing_docs
)]

use hf_crypto::Error;
use hf_crypto::envelope::{
    ChunkSink, FileMeta, Opener, PrekeySecret, Seal, Sealer, TagKey, seal_control,
};
use hf_crypto::ids::device_id;
use hf_crypto::keys::{IdentityKey, Signer};
use hf_crypto::verify;
use hf_proto::common::Verified;
use hf_proto::envelope::header::Head;
use hf_proto::envelope::manifest::Manifest;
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

fn pair() -> Pair {
    let bob = IdentityKey::generate().unwrap();
    let secret = PrekeySecret::generate();
    let p = Prekey {
        identity: bob.public(),
        created: NOW - 3600,
        recipient: secret.recipient(),
        ..Prekey::default()
    };
    let prekey = verify::prekey(bob.sign(p), NOW).unwrap();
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

/// Keeps each file's committed bytes.
#[derive(Default)]
struct Disk {
    files: Vec<Vec<u8>>,
    pending: Vec<(usize, Vec<u8>)>,
}

impl ChunkSink for Disk {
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

struct Sent {
    head: Vec<u8>,
    chunks: Vec<Vec<u8>>,
    manifest: Manifest,
}

/// Files over three chunks: an empty one, a small one, one ending at the first chunk border, a tiny one
/// and a big one.
fn sample() -> (Vec<FileMeta>, Vec<Vec<u8>>) {
    let border = CHUNK_SIZE as usize - 100;
    let contents = vec![
        Vec::new(),
        vec![b'a'; 100],
        (0..border).map(|i| (i % 251) as u8).collect(),
        b"tail\n".to_vec(),
        (0..CHUNK_SIZE as usize + 1234)
            .map(|i| (i % 241) as u8)
            .collect(),
    ];
    let names = ["empty", "small", "border", "tiny", "big"];
    let files = contents
        .iter()
        .zip(names)
        .map(|(c, name)| FileMeta {
            name: name.into(),
            size: c.len() as u64,
            media_type: "application/octet-stream".into(),
            modified: NOW,
        })
        .collect();
    (files, contents)
}

fn sent(p: &Pair) -> (Sent, Vec<Vec<u8>>) {
    let (files, contents) = sample();
    let mut sealer = Sealer::files(p.seal(&p.prekey), files, Some([3; 16])).unwrap();
    let mut chunks = Vec::new();
    let mut sink = |i: u64, bytes: &[u8]| {
        chunks.resize(chunks.len().max(i as usize), Vec::new());
        chunks[i as usize - 1].extend_from_slice(bytes);
        Ok(())
    };
    for piece in contents.concat().chunks(1_000_003) {
        sealer.write(piece, &mut sink).unwrap();
    }
    let out = sealer.finish(&mut sink).unwrap();
    let manifest = out.manifest.unverified().clone();
    assert!(chunks.len() >= 3);
    (
        Sent {
            head: out.head,
            chunks,
            manifest,
        },
        contents,
    )
}

/// The lengths each file has on disk after `done` chunks, worked out from the contents.
fn lengths(contents: &[Vec<u8>], done: u64) -> Vec<u64> {
    let total: u64 = contents.iter().map(|c| c.len() as u64).sum();
    let mut left = done.saturating_mul(CHUNK_SIZE).min(total);
    contents
        .iter()
        .map(|c| {
            let n = left.min(c.len() as u64);
            left -= n;
            n
        })
        .collect()
}

/// Reads a partial file from the contents, never past `lens[file]`: asking beyond gives a short read.
fn disk<'a>(
    contents: &'a [Vec<u8>],
    lens: &'a [u64],
) -> impl FnMut(usize, u64, &mut [u8]) -> Result<usize, Error> + 'a {
    move |file, offset, buf| {
        let start = offset as usize;
        let end = (start + buf.len())
            .min(contents[file].len())
            .min(lens[file] as usize);
        if start >= end {
            return Ok(0);
        }
        let n = end - start;
        buf[..n].copy_from_slice(&contents[file][start..end]);
        Ok(n)
    }
}

#[test]
fn restores_from_every_done_and_finishes() {
    let p = pair();
    let (s, contents) = sent(&p);
    let n = s.chunks.len() as u64;
    for done in 0..=n {
        let lens = lengths(&contents, done);
        let mut opener = p.open(&s.head, &p.secret).unwrap();
        assert_eq!(opener.committed(done), lens, "committed({done})");
        let mut read = disk(&contents, &lens);
        opener
            .restore(done, &mut read)
            .unwrap_or_else(|e| panic!("restore({done}): {e:?}"));
        let mut sink = Disk::default();
        for (i, object) in s.chunks.iter().enumerate().skip(done as usize) {
            opener.chunk(i as u64 + 1, object, &mut sink).unwrap();
        }
        let m = opener.finish().unwrap();
        assert_eq!(&*m, &s.manifest, "manifest at {done}");
        for (file, content) in contents.iter().enumerate() {
            let from = lens[file] as usize;
            let have = sink.files.get(file).map_or(&[][..], Vec::as_slice);
            assert_eq!(have, &content[from..], "file {file} at {done}");
        }
    }
}

#[test]
fn changed_restored_byte_fails_finish() {
    let p = pair();
    let (s, contents) = sent(&p);
    let n = s.chunks.len();
    for done in 1..=n {
        let lens = lengths(&contents, done as u64);
        let file = lens.iter().position(|&l| l > 0).unwrap();
        let mut changed = contents.clone();
        changed[file][0] ^= 0x01;
        let mut opener = p.open(&s.head, &p.secret).unwrap();
        let mut read = disk(&changed, &lens);
        opener.restore(done as u64, &mut read).unwrap();
        let mut sink = Disk::default();
        for (i, object) in s.chunks.iter().enumerate().skip(done) {
            opener.chunk(i as u64 + 1, object, &mut sink).unwrap();
        }
        assert_eq!(
            opener.finish().err(),
            Some(Error::Rejected),
            "changed byte at {done}"
        );
    }
}

#[test]
fn bad_restores_are_refused() {
    let p = pair();
    let (s, contents) = sent(&p);
    let n = s.chunks.len() as u64;

    // `done` over the chunk count leaves the opener fresh.
    let mut opener = p.open(&s.head, &p.secret).unwrap();
    let lens = lengths(&contents, n);
    let mut read = disk(&contents, &lens);
    assert_eq!(opener.restore(n + 1, &mut read), Err(Error::Rejected));
    assert_eq!(opener.restore(n, &mut read), Ok(()));
    assert_eq!(&*opener.finish().unwrap(), &s.manifest);

    // A second call is refused and the restored opener can still take its chunks.
    let mut opener = p.open(&s.head, &p.secret).unwrap();
    let zero = lengths(&contents, 0);
    let mut read = disk(&contents, &zero);
    opener.restore(0, &mut read).unwrap();
    assert_eq!(
        opener.restore(0, &mut read),
        Err(Error::Rejected),
        "second call"
    );
    let mut sink = Disk::default();
    for (i, object) in s.chunks.iter().enumerate() {
        opener.chunk(i as u64 + 1, object, &mut sink).unwrap();
    }
    assert_eq!(&*opener.finish().unwrap(), &s.manifest);

    // A call after a chunk is refused.
    let mut opener = p.open(&s.head, &p.secret).unwrap();
    let mut sink = Disk::default();
    opener.chunk(1, &s.chunks[0], &mut sink).unwrap();
    let mut read = disk(&contents, &zero);
    assert_eq!(
        opener.restore(1, &mut read),
        Err(Error::Rejected),
        "after chunk"
    );
    for (i, object) in s.chunks.iter().enumerate().skip(1) {
        opener.chunk(i as u64 + 1, object, &mut sink).unwrap();
    }
    assert_eq!(&*opener.finish().unwrap(), &s.manifest);

    // Not kind 1.
    let head = seal_control(&p.seal(&p.prekey), vec![0xa1, 0x01, 0x02]).unwrap();
    let mut opener = p.open(&head.head, &p.secret).unwrap();
    assert!(opener.committed(0).is_empty());
    let mut read = |_: usize, _: u64, _: &mut [u8]| Ok(0);
    assert_eq!(opener.restore(0, &mut read), Err(Error::Rejected));
}

#[test]
fn short_read_or_read_error_ends_the_transfer() {
    let p = pair();
    let (s, contents) = sent(&p);
    let n = s.chunks.len() as u64;
    let lens = lengths(&contents, n - 1);

    // On disk one byte shorter than committed: a short read.
    let mut short = contents.clone();
    let file = lens.iter().position(|&l| l > 0).unwrap();
    short[file].truncate(lens[file] as usize - 1);
    let mut opener = p.open(&s.head, &p.secret).unwrap();
    let mut read = disk(&short, &lens);
    assert_eq!(opener.restore(n - 1, &mut read), Err(Error::Rejected));
    let mut sink = Disk::default();
    let last = s.chunks[n as usize - 1].clone();
    assert_eq!(opener.chunk(n, &last, &mut sink), Err(Error::Rejected));
    assert_eq!(opener.finish().err(), Some(Error::Rejected));

    // An error of `read` is kept on every later call, like an error of the sink.
    let mut opener = p.open(&s.head, &p.secret).unwrap();
    let mut read = |_: usize, _: u64, _: &mut [u8]| Err(Error::NotFound);
    assert_eq!(opener.restore(n - 1, &mut read), Err(Error::NotFound));
    assert_eq!(opener.chunk(n, &last, &mut sink), Err(Error::NotFound));
    assert_eq!(opener.finish().err(), Some(Error::NotFound));
}

#[test]
fn wrong_chunk_after_restore_can_be_retried() {
    let p = pair();
    let (s, contents) = sent(&p);
    let lens = lengths(&contents, 1);
    let mut opener = p.open(&s.head, &p.secret).unwrap();
    let mut read = disk(&contents, &lens);
    opener.restore(1, &mut read).unwrap();
    let mut sink = Disk::default();
    assert_eq!(
        opener.chunk(2, &s.chunks[0], &mut sink),
        Err(Error::Rejected),
        "wrong object"
    );
    assert_eq!(
        opener.chunk(3, &s.chunks[2], &mut sink),
        Err(Error::Rejected),
        "out of order"
    );
    assert_eq!(
        opener.chunk(1, &s.chunks[0], &mut sink),
        Err(Error::Rejected),
        "committed already"
    );
    for (i, object) in s.chunks.iter().enumerate().skip(1) {
        opener.chunk(i as u64 + 1, object, &mut sink).unwrap();
    }
    assert_eq!(&*opener.finish().unwrap(), &s.manifest);
}

/// A disk that takes the bytes and cannot keep them.
struct NoSync;

impl ChunkSink for NoSync {
    fn write(&mut self, _: usize, _: &[u8]) -> Result<(), Error> {
        Ok(())
    }

    fn commit(&mut self) -> Result<(), Error> {
        Err(Error::Internal)
    }

    fn abort(&mut self) {}
}

#[test]
fn a_chunk_that_cannot_be_committed_ends_the_transfer() {
    let p = pair();
    let (s, _) = sent(&p);
    let mut opener = p.open(&s.head, &p.secret).unwrap();
    let first = &s.chunks[0];
    assert_eq!(opener.chunk(1, first, &mut NoSync), Err(Error::Internal));
    // Not on a disk that works either: what it counted and what is there could differ.
    let mut sink = Disk::default();
    assert_eq!(opener.chunk(1, first, &mut sink), Err(Error::Internal));
    assert_eq!(
        opener.chunk(2, &s.chunks[1], &mut sink),
        Err(Error::Internal)
    );
    assert!(sink.files.is_empty());
    let mut read = |_: usize, _: u64, _: &mut [u8]| Ok(0);
    assert_eq!(opener.restore(0, &mut read), Err(Error::Internal));
    assert_eq!(opener.finish().err(), Some(Error::Internal));
}
