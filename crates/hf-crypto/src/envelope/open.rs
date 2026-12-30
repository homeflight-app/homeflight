//! Opening an envelope (wire.md §4.6): the checks of steps 3 to 6 on the head, then step 9 on each chunk
//! and the file hashes of step 10.

use std::io::{ErrorKind, Read};

use hf_proto::common::{Id16, Verified};
use hf_proto::envelope::chunk::chunk_len;
use hf_proto::envelope::header::Head;
use hf_proto::envelope::manifest::{self, KIND_FILES, Manifest, SignedManifest};
use hf_proto::limits::{CHUNK_OBJECT_MAX, CHUNK_SIZE, MANIFEST_PLAINTEXT_MAX};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

use super::body::Files;
use super::{PrekeySecret, TagKey, age_io};
use crate::Error;
use crate::kdf::Tag;
use crate::verify;

/// The longest manifest age object: 3 MiB of plaintext with the same room as a chunk for the age header
/// and tags (§4.3, §4.4 rule 5).
const MANIFEST_OBJECT_MAX: u64 = MANIFEST_PLAINTEXT_MAX + (CHUNK_OBJECT_MAX - CHUNK_SIZE);

/// Where the plaintext of a chunk goes while [`Opener::chunk`] decrypts it (§4.6 steps 9 and 10).
///
/// `write` gets the file bytes of the chunk as age decrypts them, a segment (64 KiB) at a time, before the
/// chunk is fully checked: they go to temporary storage. Then exactly one of `commit` (every check passed:
/// keep what `write` got since the last `commit` or `abort`) or `abort` (the chunk failed: discard it) is
/// called. Bytes of a bad chunk may reach temporary storage but never a committed output.
pub trait ChunkSink {
    /// Bytes of file `file` (index in manifest order), not yet checked.
    ///
    /// # Errors
    /// The sink's own error; it ends the transfer.
    fn write(&mut self, file: usize, data: &[u8]) -> Result<(), Error>;

    /// The chunk passed: keep its bytes.
    ///
    /// # Errors
    /// The sink's own error; it ends the transfer.
    fn commit(&mut self) -> Result<(), Error>;

    /// The chunk failed: drop the bytes `write` got since the last `commit` or `abort`.
    fn abort(&mut self);
}

/// A transfer whose head passed steps 3 to 6 of §4.6. Steps 7 (replay) and 8 (kind and permission) are
/// the caller's, on [`Opener::manifest`], before it fetches any chunk. Then each chunk goes through
/// [`Opener::chunk`] in order, and [`Opener::finish`] checks the files.
///
/// Memory: a chunk is decrypted a segment at a time into the caller's [`ChunkSink`], so the opener holds
/// no plaintext beyond one 64 KiB segment, whatever the chunk size (the iOS notification extension has
/// about 24 MiB in all).
pub struct Opener<'k> {
    prekey: &'k PrekeySecret,
    manifest: Verified<Manifest>,
    files: Option<Files>,
    file_bytes: u64,
    next: u64,
    restored: bool,
    failed: Option<Error>,
}

impl<'k> Opener<'k> {
    /// Steps 3 to 6 of §4.6 on a head decoded with [`Head::receive`] (step 1), with the prekey the caller
    /// found for header key 4 (step 2). `own_device` is this device's id; `now` its clock.
    ///
    /// `relation` decides every rule of step 4 that is not the signature. It gets the manifest whose
    /// signature has just been checked (sender, kind and, for kind 2, the control map) and returns the tag
    /// key the sender tag must match (§4.2), or `None` to refuse: the sender is not a known relation or own
    /// device, is blocked or revoked, is a contact's guardian sending what §3.5 rule 2 does not allow it
    /// (any kind 1, or a control type outside its list), or is an unknown identity sending anything but a
    /// `peer-removed` that proves it a member of a pinned state (§3.5 rule 3). Such a `peer-removed` is
    /// tagged with the token the receiver issued to that relation, which every own device of the peer holds
    /// (§4.2). Nothing the caller decides after `open` returns is covered by its single `Rejected`.
    ///
    /// # Errors
    /// `Rejected` on any failure, whichever check it was.
    pub fn open(
        head: &Head,
        prekey: &'k PrekeySecret,
        own_device: &Id16,
        now: u64,
        relation: impl FnOnce(&Verified<Manifest>) -> Option<TagKey>,
    ) -> Result<Self, Error> {
        Self::checks(head, prekey, own_device, now, relation).map_err(|_| Error::Rejected)
    }

    fn checks(
        head: &Head,
        prekey: &'k PrekeySecret,
        own_device: &Id16,
        now: u64,
        relation: impl FnOnce(&Verified<Manifest>) -> Option<TagKey>,
    ) -> Result<Self, Error> {
        let header = &head.header;
        // Step 3: the object's length before decrypting, then the padding.
        if head.manifest.len() as u64 > MANIFEST_OBJECT_MAX {
            return Err(Error::Rejected);
        }
        let plaintext = age_io::open(&prekey.0, &head.manifest, MANIFEST_PLAINTEXT_MAX)?;
        let signed = SignedManifest::decode_padded(&plaintext)?;
        // Step 4.
        let verified = verify::manifest(signed)?;
        let tag_key = relation(&verified).ok_or(Error::Rejected)?;
        // Step 5: the sender tag, then the fields against the header and the receiver; step 6.
        if tag_key.tag(&header.transfer_id) != Tag::from_bytes(header.sender_tag) {
            return Err(Error::Rejected);
        }
        manifest::open(&plaintext, header, own_device, now)?;
        let sizes: Option<Vec<u64>> = (verified.kind == KIND_FILES)
            .then(|| verified.files.iter().flatten().map(|f| f.size).collect());
        let file_bytes = sizes.iter().flatten().sum();
        Ok(Opener {
            prekey,
            manifest: verified,
            files: sizes.map(Files::new),
            file_bytes,
            next: 1,
            restored: false,
            failed: None,
        })
    }

    /// The verified manifest, for the caller's steps 7 and 8.
    #[must_use]
    pub fn manifest(&self) -> &Verified<Manifest> {
        &self.manifest
    }

    /// The length each file must have on disk after `done` chunks of a kind-1 transfer were committed
    /// (none for any other kind, or beyond the end of the files).
    #[must_use]
    pub fn committed(&self, done: u64) -> Vec<u64> {
        self.files
            .as_ref()
            .map_or_else(Vec::new, |files| files.committed(done))
    }

    /// Continues a kind-1 transfer from the `done` chunks already committed, on a fresh opener: `read`
    /// fills a buffer with the bytes of `file` at `offset` on disk (the lengths of [`Opener::committed`]).
    /// The opener hashes those bytes again and expects chunk `done + 1` next, so `finish` still checks
    /// every file. Padding is never on disk.
    ///
    /// A short read or an error of `read` ends the transfer like an error of the sink: every later call
    /// returns it. A call when the opener is not fresh and kind 1, or with `done` over the chunk count,
    /// is refused and leaves the opener as it was.
    ///
    /// # Errors
    /// `Rejected` on a refused call or a short read; `read`'s error.
    pub fn restore(
        &mut self,
        done: u64,
        read: &mut impl FnMut(usize, u64, &mut [u8]) -> Result<usize, Error>,
    ) -> Result<(), Error> {
        if let Some(e) = self.failed {
            return Err(e);
        }
        if self.restored || self.next != 1 {
            return Err(Error::Rejected);
        }
        let Some(chunks) = self.manifest.chunks.as_ref() else {
            return Err(Error::Rejected);
        };
        if done > chunks.len() as u64 {
            return Err(Error::Rejected);
        }
        let Some(files) = self.files.as_mut() else {
            return Err(Error::Rejected);
        };
        self.restored = true;
        let lengths = files.committed(done);
        let mut buf = Zeroizing::new(vec![0u8; age_io::PIECE]);
        for (file, len) in lengths.into_iter().enumerate() {
            let mut offset = 0u64;
            while offset < len {
                let take = usize::try_from(len - offset)
                    .map_or(age_io::PIECE, |left| left.min(age_io::PIECE));
                let piece = &mut buf[..take];
                match read(file, offset, piece) {
                    Ok(n) if n == take => {}
                    Ok(_) => {
                        self.failed = Some(Error::Rejected);
                        return Err(Error::Rejected);
                    }
                    Err(e) => {
                        self.failed = Some(e);
                        return Err(e);
                    }
                }
                if let Err(e) = files.feed(piece, &mut |_, _| Ok(())) {
                    self.failed = Some(e);
                    return Err(e);
                }
                offset += take as u64;
            }
        }
        self.next = done + 1;
        Ok(())
    }

    /// Step 9 for chunk `index` (1-based; chunks come in order): its size and BLAKE3 against the manifest
    /// before decrypting, then its plaintext streamed to `sink` with its length and padding checked; `sink`
    /// gets `commit` only when every check passed, `abort` otherwise. Padding never reaches `sink`.
    ///
    /// A refused chunk leaves the opener as it was: it can be fetched again (`chunk-retry`) and given with
    /// the same index. An error of `sink` itself ends the transfer: every later call returns it.
    ///
    /// # Errors
    /// `Rejected` when the chunk fails, is out of order or the transfer is not kind 1; `sink`'s error.
    pub fn chunk(
        &mut self,
        index: u64,
        object: &[u8],
        sink: &mut impl ChunkSink,
    ) -> Result<(), Error> {
        if let Some(e) = self.failed {
            return Err(e);
        }
        let want = self.precheck(index, object)?;
        let Some(files) = self.files.as_mut() else {
            return Err(Error::Rejected);
        };
        let mark = files.mark();
        let start = (index - 1) * CHUNK_SIZE;
        let in_files = self.file_bytes.saturating_sub(start).min(want);
        match stream(&self.prekey.0, object, want, in_files, files, sink) {
            Ok(()) => {}
            Err(Fail::Chunk) => {
                sink.abort();
                files.reset(mark);
                return Err(Error::Rejected);
            }
            Err(Fail::Sink(e)) => {
                sink.abort();
                self.failed = Some(e);
                return Err(e);
            }
        }
        if let Err(e) = sink.commit() {
            self.failed = Some(e);
            return Err(e);
        }
        self.next += 1;
        Ok(())
    }

    /// Whether `object` has the length and the hash that the manifest gives for the chunk `index`.
    #[must_use]
    pub fn matches(&self, index: u64, object: &[u8]) -> bool {
        let hashes = self.manifest.chunks.as_ref();
        let at = usize::try_from(index.wrapping_sub(1)).ok();
        let expected = at.and_then(|i| hashes?.get(i));
        expected.is_some_and(|expected| {
            object.len() as u64 <= CHUNK_OBJECT_MAX
                && bool::from(blake3::hash(object).as_bytes().ct_eq(expected))
        })
    }

    /// The checks of step 9 before decrypting; the chunk's plaintext length.
    fn precheck(&self, index: u64, object: &[u8]) -> Result<u64, Error> {
        if index != self.next || !self.matches(index, object) {
            return Err(Error::Rejected);
        }
        let padded = self.manifest.padded_size;
        padded
            .and_then(|padded| chunk_len(padded, index))
            .ok_or(Error::Rejected)
    }

    /// Step 10: every chunk was accepted and each file's BLAKE3 matches its entry. Only then may the
    /// caller rename its `.partial` files. A kind-2 or unknown-kind transfer has nothing to check.
    ///
    /// # Errors
    /// `Rejected` when a chunk is missing or a file hash differs; the error that ended the transfer.
    pub fn finish(self) -> Result<Verified<Manifest>, Error> {
        if let Some(e) = self.failed {
            return Err(e);
        }
        let Some(files) = &self.files else {
            return Ok(self.manifest);
        };
        let got = files.hashes().ok_or(Error::Rejected)?;
        let entries = self.manifest.files.as_deref().unwrap_or_default();
        let same = got.len() == entries.len()
            && got
                .iter()
                .zip(entries)
                .fold(true, |ok, (h, e)| ok & bool::from(h.ct_eq(&e.hash)));
        let count = self.manifest.chunks.as_ref().map_or(0, Vec::len) as u64;
        if same && self.next == count + 1 {
            Ok(self.manifest)
        } else {
            Err(Error::Rejected)
        }
    }
}

impl core::fmt::Debug for Opener<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Opener")
            .field("transfer_id", &self.manifest.transfer_id)
            .field("next", &self.next)
            .finish_non_exhaustive()
    }
}

/// Why a chunk did not pass: the chunk itself, or the caller's sink.
enum Fail {
    Chunk,
    Sink(Error),
}

/// Decrypts `object` a segment at a time: the first `in_files` bytes go through `files` to `sink`, the rest
/// must be zero, and the plaintext must be exactly `want` bytes long.
fn stream(
    identity: &age::pq::Identity,
    object: &[u8],
    want: u64,
    in_files: u64,
    files: &mut Files,
    sink: &mut impl ChunkSink,
) -> Result<(), Fail> {
    let mut reader = age_io::reader(identity, object).map_err(|_| Fail::Chunk)?;
    let mut buf = Zeroizing::new(vec![0u8; age_io::PIECE]);
    let mut got = 0u64;
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return Err(Fail::Chunk),
        };
        let piece = &buf[..n];
        if got + n as u64 > want {
            return Err(Fail::Chunk);
        }
        let split = usize::try_from(in_files.saturating_sub(got)).map_or(n, |s| s.min(n));
        if piece[split..].iter().any(|b| *b != 0) {
            return Err(Fail::Chunk);
        }
        let mut sink_error = None;
        files
            .feed(&piece[..split], &mut |f, d| {
                sink.write(f, d).inspect_err(|e| sink_error = Some(*e))
            })
            .map_err(|e| Fail::Sink(sink_error.unwrap_or(e)))?;
        got += n as u64;
    }
    if got == want {
        Ok(())
    } else {
        Err(Fail::Chunk)
    }
}
