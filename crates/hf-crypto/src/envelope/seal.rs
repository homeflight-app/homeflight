//! Sealing an envelope (wire.md §4.1 to §4.5).

use hf_proto::common::{Hash32, Id16, Signed, Verified};
use hf_proto::envelope::chunk::chunk_count;
use hf_proto::envelope::header::{EnvelopeHeader, Head};
use hf_proto::envelope::manifest::{
    self, FileEntry, KIND_CONTROL, KIND_FILES, Manifest, SignedManifest,
};
use hf_proto::envelope::padme::padme;
use hf_proto::identity::prekey::Prekey;
use hf_proto::limits::{
    CHUNK_OBJECT_MAX, CHUNK_SIZE, FILES_PER_TRANSFER, MAX_WAIT, PREKEY_AGE_MAX, TIME_LIMIT,
};

use super::TagKey;
use super::age_io::{self, ObjectWriter};
use super::body::Files;
use crate::Error;
use crate::ids::device_id;
use crate::keys::{IdentityKey, Signer};
use crate::random;

/// Padding bytes, written a piece at a time.
static ZEROS: [u8; 65536] = [0; 65536];

/// What a manifest needs besides its body: the sender, the recipient's prekey, the sender tag key and the
/// manifest's times (§4.3 keys 5 and 6).
#[derive(Debug)]
pub struct Seal<'a> {
    /// The sender's identity key; it signs the manifest.
    pub key: &'a IdentityKey,
    /// The recipient's prekey; its identity gives the recipient device id.
    pub to: &'a Verified<Prekey>,
    /// The key of the sender tag the recipient expects from this sender (§4.2).
    pub tag_key: TagKey,
    /// Manifest key 5; also the sender's clock for the checks of §4.6 step 6.
    pub created: u64,
    /// Manifest key 6.
    pub expires: u64,
}

/// A sealed head and the manifest it carries, which the sender keeps: an `ack` names its hash (§4.6), and a
/// resend starts from it ([`super::ResendSealer`]).
#[derive(Debug)]
pub struct Sealed {
    /// The encoded head, object 0.
    pub head: Vec<u8>,
    /// The signed manifest inside the head.
    pub manifest: SignedManifest,
}

/// A file of a kind-1 transfer, without its hash: the sealer computes it from the bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileMeta {
    /// File name, a single path component of 1 to 255 bytes.
    pub name: String,
    /// Size in bytes.
    pub size: u64,
    /// Media type, 1 to 127 bytes.
    pub media_type: String,
    /// Modification time.
    pub modified: u64,
}

/// The chunk object being written, with the BLAKE3 and length of what has gone out of it.
struct Chunk {
    writer: ObjectWriter,
    hasher: blake3::Hasher,
    size: u64,
}

/// Seals a kind-1 transfer. Write the files' contents in order with [`Sealer::write`]; [`Sealer::finish`]
/// pads the body and returns the head (object 0), which carries the hash of every chunk.
///
/// Chunk objects stream out: the sink gets the bytes of object `index` (1-based) in order, a segment
/// (64 KiB) at a time, so the sealer holds no more than one segment. Object `index` is complete when the
/// sink first gets bytes of `index + 1`, or when `finish` returns.
///
/// After any error the sealer is spent: every later call returns the same error, and the caller drops
/// the objects it has.
pub struct Sealer<'a> {
    seal: Seal<'a>,
    to: age::pq::Recipient,
    manifest: Manifest,
    files: Files,
    padding: u64,
    chunk: Option<Chunk>,
    hashes: Vec<Hash32>,
    /// For a resend: the file hashes of the manifest sent last, which the files must still have.
    pub(super) expected: Option<Vec<Hash32>>,
    failed: Option<Error>,
}

impl<'a> Sealer<'a> {
    /// A new transfer with a random transfer id (§2.5) carrying `files`, asking for `folder_id`.
    ///
    /// # Errors
    /// `Rejected` when the prekey's recipient does not parse; `BadRequest` when the files do not fit a
    /// manifest (none, too many, a bad name, sizes over 256 GiB, a manifest over 3 MiB) or the times break
    /// §4.6 step 6; `Internal` when the generator fails.
    pub fn files(
        seal: Seal<'a>,
        files: Vec<FileMeta>,
        folder_id: Option<Id16>,
    ) -> Result<Self, Error> {
        Self::new(seal, files, folder_id, random::bytes()?, 0)
    }

    pub(super) fn new(
        seal: Seal<'a>,
        files: Vec<FileMeta>,
        folder_id: Option<Id16>,
        transfer_id: Id16,
        resend: u64,
    ) -> Result<Self, Error> {
        if files.is_empty() || files.len() as u64 > FILES_PER_TRANSFER {
            return Err(Error::BadRequest);
        }
        times(&seal)?;
        let to = age_io::recipient(&seal.to.recipient)?;
        let total = files
            .iter()
            .try_fold(0u64, |acc, f| acc.checked_add(f.size))
            .ok_or(Error::BadRequest)?;
        let padded = padme(total).ok_or(Error::BadRequest)?;
        let count = chunk_count(padded).map_err(|_| Error::BadRequest)?;
        let mut manifest = base(&seal, transfer_id, KIND_FILES, resend);
        manifest.folder_id = folder_id;
        manifest.chunk_size = Some(CHUNK_SIZE);
        manifest.padded_size = Some(padded);
        manifest.chunks = Some(vec![
            [0; 32];
            usize::try_from(count).map_err(|_| Error::BadRequest)?
        ]);
        let sizes = files.iter().map(|f| f.size).collect();
        manifest.files = Some(files.into_iter().map(entry).collect());
        // The real manifest differs only in hashes and signature: same size, same structure.
        padded_plaintext(&Signed::new(manifest.clone(), [0; 64]))?;
        Ok(Sealer {
            seal,
            to,
            manifest,
            files: Files::new(sizes),
            padding: padded - total,
            chunk: None,
            hashes: Vec::new(),
            expected: None,
            failed: None,
        })
    }

    /// The transfer id, also manifest key 1.
    #[must_use]
    pub fn transfer_id(&self) -> Id16 {
        self.manifest.transfer_id
    }

    /// Takes the next bytes of the files, in manifest order.
    ///
    /// # Errors
    /// `BadRequest` past the sum of the file sizes; the sink's error; `Internal` when age fails. Then
    /// every later call returns the same error.
    pub fn write(
        &mut self,
        data: &[u8],
        sink: &mut impl FnMut(u64, &[u8]) -> Result<(), Error>,
    ) -> Result<(), Error> {
        if let Some(e) = self.failed {
            return Err(e);
        }
        let got = self.take(data, sink);
        if let Err(e) = got {
            self.failed = Some(e);
        }
        got
    }

    fn take(
        &mut self,
        data: &[u8],
        sink: &mut impl FnMut(u64, &[u8]) -> Result<(), Error>,
    ) -> Result<(), Error> {
        if data.len() as u64 > self.files.remaining() {
            return Err(Error::BadRequest);
        }
        self.files.feed(data, &mut |_, _| Ok(()))?;
        self.body(data, sink)
    }

    fn body(
        &mut self,
        mut data: &[u8],
        sink: &mut impl FnMut(u64, &[u8]) -> Result<(), Error>,
    ) -> Result<(), Error> {
        while !data.is_empty() {
            let index = self.hashes.len() as u64 + 1;
            let chunk = match &mut self.chunk {
                Some(c) => c,
                None => self.chunk.insert(Chunk {
                    writer: ObjectWriter::new(&self.to)?,
                    hasher: blake3::Hasher::new(),
                    size: 0,
                }),
            };
            let room = usize::try_from(CHUNK_SIZE - chunk.writer.len()).unwrap_or(usize::MAX);
            let (now, rest) = data.split_at(room.min(data.len()));
            let Chunk {
                writer,
                hasher,
                size,
            } = chunk;
            writer.write(now, &mut out(index, hasher, size, sink))?;
            data = rest;
            if writer.len() == CHUNK_SIZE {
                self.flush(sink)?;
            }
        }
        Ok(())
    }

    fn flush(
        &mut self,
        sink: &mut impl FnMut(u64, &[u8]) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let index = self.hashes.len() as u64 + 1;
        if let Some(Chunk {
            writer,
            mut hasher,
            mut size,
        }) = self.chunk.take()
        {
            writer.finish(&mut out(index, &mut hasher, &mut size, sink))?;
            // §4.4 rule 5: always true with one recipient, checked so that no receiver refuses it.
            if size > CHUNK_OBJECT_MAX {
                return Err(Error::Internal);
            }
            self.hashes.push(*hasher.finalize().as_bytes());
        }
        Ok(())
    }

    /// Pads the body, seals the last chunk and returns the head.
    ///
    /// # Errors
    /// `BadRequest` when fewer bytes were written than the file sizes add up to, or, for a resend, when a
    /// file's hash differs from the manifest sent last; the sink's error; `Internal` when age fails; the
    /// error of an earlier call.
    pub fn finish(
        mut self,
        sink: &mut impl FnMut(u64, &[u8]) -> Result<(), Error>,
    ) -> Result<Sealed, Error> {
        if let Some(e) = self.failed {
            return Err(e);
        }
        let hashes = self.files.hashes().ok_or(Error::BadRequest)?.to_vec();
        if self.expected.as_ref().is_some_and(|e| *e != hashes) {
            return Err(Error::BadRequest);
        }
        while self.padding > 0 {
            let n = usize::try_from(self.padding).map_or(ZEROS.len(), |p| p.min(ZEROS.len()));
            self.body(&ZEROS[..n], sink)?;
            self.padding -= n as u64;
        }
        self.flush(sink)?;
        let mut manifest = self.manifest;
        for (entry, hash) in manifest.files.iter_mut().flatten().zip(hashes) {
            entry.hash = hash;
        }
        manifest.chunks = Some(self.hashes);
        head(&self.seal, &self.to, manifest)
    }
}

/// The sink of chunk object `index`, hashing and counting what goes to it.
fn out<'s>(
    index: u64,
    hasher: &'s mut blake3::Hasher,
    size: &'s mut u64,
    sink: &'s mut impl FnMut(u64, &[u8]) -> Result<(), Error>,
) -> impl FnMut(&[u8]) -> Result<(), Error> + 's {
    move |bytes| {
        hasher.update(bytes);
        *size += bytes.len() as u64;
        sink(index, bytes)
    }
}

/// Seals a kind-2 envelope carrying the encoded `control` map (§7): a head with no chunks.
///
/// # Errors
/// `Rejected` when the prekey's recipient does not parse; `BadRequest` when the manifest does not decode or
/// the times break §4.6 step 6; `Internal` when the generator or age fails.
pub fn seal_control(seal: &Seal<'_>, control: Vec<u8>) -> Result<Sealed, Error> {
    times(seal)?;
    let to = age_io::recipient(&seal.to.recipient)?;
    let mut manifest = base(seal, random::bytes()?, KIND_CONTROL, 0);
    manifest.control = Some(control);
    head(seal, &to, manifest)
}

/// The freshness rules of §4.6 step 6 that do not depend on the receiver's clock, with the sender's clock
/// at `created`: `created ≤ expires`, `expires - created ≤ 7 days`, `expires ≤ prekey created + 14 days`.
pub(super) fn times(seal: &Seal<'_>) -> Result<(), Error> {
    let wait_ok = seal
        .expires
        .checked_sub(seal.created)
        .is_some_and(|w| w <= MAX_WAIT);
    let prekey_ok = seal
        .to
        .created
        .checked_add(PREKEY_AGE_MAX)
        .is_some_and(|last| seal.expires <= last);
    if wait_ok && prekey_ok {
        Ok(())
    } else {
        Err(Error::BadRequest)
    }
}

pub(super) fn base(seal: &Seal<'_>, transfer_id: Id16, kind: u64, resend: u64) -> Manifest {
    Manifest {
        transfer_id,
        kind,
        sender: seal.key.public(),
        recipient: device_id(&seal.to.identity),
        created: seal.created,
        expires: seal.expires,
        resend,
        prekey_created: seal.to.created,
        ..Manifest::default()
    }
}

fn entry(f: FileMeta) -> FileEntry {
    FileEntry {
        name: f.name,
        size: f.size,
        media_type: f.media_type,
        // A receiver would refuse the whole transfer for a date past the limit: such a one says nothing.
        modified: Some(f.modified).filter(|t| *t < TIME_LIMIT).unwrap_or(0),
        ..FileEntry::default()
    }
}

/// The padded plaintext, refused unless a receiver would decode it (§4.3).
fn padded_plaintext(signed: &SignedManifest) -> Result<Vec<u8>, Error> {
    let plaintext = signed.encode_padded();
    SignedManifest::decode_padded(&plaintext).map_err(|_| Error::BadRequest)?;
    Ok(plaintext)
}

/// Signs `manifest`, seals it and wraps it in a head with its clear header (§4.1). The head passes the
/// receiver's checks of §4.6 steps 3, 5 and 6 at the sender's clock before it leaves.
pub(super) fn head(
    seal: &Seal<'_>,
    to: &age::pq::Recipient,
    manifest: Manifest,
) -> Result<Sealed, Error> {
    let padded_size = manifest.padded_size.unwrap_or(0);
    let header = EnvelopeHeader {
        transfer_id: manifest.transfer_id,
        padded_size,
        prekey_created: seal.to.created,
        chunk_count: chunk_count(padded_size).map_err(|_| Error::BadRequest)?,
        sender_tag: seal.tag_key.tag(&manifest.transfer_id).to_bytes(),
        ..EnvelopeHeader::default()
    };
    let recipient = manifest.recipient;
    let signed = seal.key.sign(manifest);
    let plaintext = padded_plaintext(&signed)?;
    manifest::open(&plaintext, &header, &recipient, seal.created).map_err(|_| Error::Internal)?;
    let head = Head {
        header,
        manifest: age_io::seal(to, &plaintext)?,
        ..Head::default()
    };
    Ok(Sealed {
        head: head.encode(),
        manifest: signed,
    })
}
