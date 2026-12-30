//! The manifest (wire.md §4.3) and its padded plaintext.

mod check;

pub use check::open;

use crate::Error;
use crate::cbor::{Reader, write_array_head, write_bytes, write_text};
use crate::common::{
    Ext, Hash32, Id16, MapWriter, Message, PublicKey, Signable, Signed, codec, read_map, require,
};
use crate::envelope::padme::padme;
use crate::limits::{
    CHUNK_SIZE, CHUNKS_PER_TRANSFER, FILE_NAME_MAX, FILES_PER_TRANSFER, MANIFEST_PLAINTEXT_MAX,
    MEDIA_TYPE_MAX,
};

/// Payload kind 1: files.
pub const KIND_FILES: u64 = 1;
/// Payload kind 2: control (§7).
pub const KIND_CONTROL: u64 = 2;
/// Payload kind 3: note (§4.8).
pub const KIND_NOTE: u64 = 3;

/// `file-entry` of a kind-1 manifest.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileEntry {
    /// Key 1: file name, 1 to 255 bytes of UTF-8. Not sanitised here: `/`, NUL, `..` and names repeated in
    /// one manifest all reach the receiver's one sanitiser (§4.3).
    pub name: String,
    /// Key 2: size in bytes.
    pub size: u64,
    /// Key 3: media type, 1 to 127 bytes.
    pub media_type: String,
    /// Key 4: modification time.
    pub modified: u64,
    /// Key 5: BLAKE3 of the plaintext file.
    pub hash: Hash32,
    /// Unknown keys.
    pub ext: Ext,
}

impl Message for FileEntry {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let mut f = FileEntry::default();
        let mut seen = 0u64;
        read_map(r, None, &mut f.ext, |key, r| {
            match key {
                1 => r.text(1, FILE_NAME_MAX)?.clone_into(&mut f.name),
                2 => f.size = r.uint()?,
                3 => r.text(1, MEDIA_TYPE_MAX)?.clone_into(&mut f.media_type),
                4 => f.modified = r.time()?,
                5 => f.hash = r.fixed()?,
                _ => return Ok(false),
            }
            seen |= 1 << key;
            Ok(true)
        })?;
        require(seen, 0b11_1110)?;
        Ok(f)
    }

    fn write(&self, out: &mut Vec<u8>) {
        MapWriter::default()
            .field(1, |o| write_text(o, &self.name))
            .uint(2, self.size)
            .field(3, |o| write_text(o, &self.media_type))
            .uint(4, self.modified)
            .bytes(5, &self.hash)
            .finish(&self.ext, out);
    }
}

/// `manifest`, signed as `signed<manifest>` with domain `homeflight/v1/manifest`. `kind` is kept as a
/// number: a receiver answers an unknown kind with `unsupported` (§7.3).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Manifest {
    /// Key 1: MUST equal header key 2.
    pub transfer_id: Id16,
    /// Key 2: [`KIND_FILES`], [`KIND_CONTROL`] or [`KIND_NOTE`].
    pub kind: u64,
    /// Key 3: identity of the signer.
    pub sender: PublicKey,
    /// Key 4: recipient device id.
    pub recipient: Id16,
    /// Key 5: when the manifest was signed.
    pub created: u64,
    /// Key 6: last moment any holder may keep the envelope.
    pub expires: u64,
    /// Key 7: 0 for the original, n for the n-th resend.
    pub resend: u64,
    /// Key 8: MUST equal header key 4.
    pub prekey_created: u64,
    /// Key 9: folder asked for (kind 1).
    pub folder_id: Option<Id16>,
    /// Key 10: 1 to 4096 files (kind 1).
    pub files: Option<Vec<FileEntry>>,
    /// Key 11: present only as 16 MiB (kind 1).
    pub chunk_size: Option<u64>,
    /// Key 12: BLAKE3 of each encrypted chunk object, in order (kind 1).
    pub chunks: Option<Vec<Hash32>>,
    /// Key 13: MUST equal header key 3 (kind 1).
    pub padded_size: Option<u64>,
    /// Key 14: the encoded control map (kind 2), checked as a well-formed map; its content is decoded by
    /// the control messages.
    pub control: Option<Vec<u8>>,
    /// Key 15: the encoded note map (kind 3), checked as a well-formed map; decoded by
    /// [`crate::envelope::note::Note`].
    pub note: Option<Vec<u8>>,
    /// `crit` and unknown keys.
    pub ext: Ext,
}

const MANIFEST_KEYS: [u64; 15] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];

impl Manifest {
    fn read_field(&mut self, key: u64, r: &mut Reader<'_>) -> Result<bool, Error> {
        match key {
            1 => self.transfer_id = r.fixed()?,
            2 => self.kind = r.uint()?,
            3 => self.sender = r.fixed()?,
            4 => self.recipient = r.fixed()?,
            5 => self.created = r.time()?,
            6 => self.expires = r.time()?,
            7 => self.resend = r.uint()?,
            8 => self.prekey_created = r.time()?,
            9 => self.folder_id = Some(r.fixed()?),
            10 => self.files = Some(r.array(1, FILES_PER_TRANSFER, 1, FileEntry::read)?),
            11 if r.uint()? == CHUNK_SIZE => self.chunk_size = Some(CHUNK_SIZE),
            12 => self.chunks = Some(r.array(0, CHUNKS_PER_TRANSFER, 33, Reader::fixed)?),
            13 => self.padded_size = Some(r.uint()?),
            14 if r.at_map() => self.control = Some(r.skip()?.to_vec()),
            15 if r.at_map() => self.note = Some(r.skip()?.to_vec()),
            11 | 14 | 15 => return Err(Error::BadRequest),
            _ => return Ok(false),
        }
        Ok(true)
    }
}

impl Message for Manifest {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let mut m = Manifest::default();
        let mut seen = 0u64;
        let mut ext = Ext::default();
        read_map(r, Some(&MANIFEST_KEYS), &mut ext, |key, r| {
            let known = m.read_field(key, r)?;
            if known {
                seen |= 1 << key;
            }
            Ok(known)
        })?;
        m.ext = ext;
        require(seen, 0b1_1111_1110)?;
        Ok(m)
    }

    fn write(&self, out: &mut Vec<u8>) {
        let mut w = MapWriter::default();
        w.bytes(1, &self.transfer_id)
            .uint(2, self.kind)
            .bytes(3, &self.sender)
            .bytes(4, &self.recipient)
            .uint(5, self.created)
            .uint(6, self.expires)
            .uint(7, self.resend)
            .uint(8, self.prekey_created);
        if let Some(v) = &self.folder_id {
            w.bytes(9, v);
        }
        if let Some(files) = &self.files {
            w.field(10, |o| {
                write_array_head(o, files.len());
                for f in files {
                    f.write(o);
                }
            });
        }
        if let Some(v) = self.chunk_size {
            w.uint(11, v);
        }
        if let Some(chunks) = &self.chunks {
            w.field(12, |o| {
                write_array_head(o, chunks.len());
                for c in chunks {
                    write_bytes(o, c);
                }
            });
        }
        if let Some(v) = self.padded_size {
            w.uint(13, v);
        }
        if let Some(v) = &self.control {
            w.field(14, |o| o.extend_from_slice(v));
        }
        if let Some(v) = &self.note {
            w.field(15, |o| o.extend_from_slice(v));
        }
        w.finish(&self.ext, out);
    }
}

impl Signable for Manifest {
    const DOMAIN: &'static str = "homeflight/v1/manifest";
    const MAX_SIGNED: u64 = MANIFEST_PLAINTEXT_MAX;
}

codec!(Manifest, MANIFEST_PLAINTEXT_MAX);

/// `signed-manifest = signed<manifest>`.
pub type SignedManifest = Signed<Manifest>;

impl SignedManifest {
    /// The manifest plaintext: the encoded signed manifest followed by zero bytes up to `padme(length)`.
    #[must_use]
    pub fn encode_padded(&self) -> Vec<u8> {
        let mut out = self.encode();
        let len = out.len() as u64;
        let padded = padme(len)
            .and_then(|p| usize::try_from(p).ok())
            .unwrap_or(out.len());
        out.resize(padded, 0);
        out
    }

    /// Decodes a manifest plaintext (§4.3): exactly one item, then only zero bytes, with a total length of
    /// `padme(item length)`. No cross-checks: see [`open`] for those.
    ///
    /// # Errors
    /// `BadRequest` for a plaintext over 3 MiB, a bad item or bad padding.
    pub fn decode_padded(plaintext: &[u8]) -> Result<Self, Error> {
        if plaintext.len() as u64 > MANIFEST_PLAINTEXT_MAX {
            return Err(Error::BadRequest);
        }
        let mut r = Reader::new(plaintext);
        let signed = Self::read(&mut r)?;
        let (item, padding) = plaintext.split_at(r.position());
        if padme(item.len() as u64) != Some(plaintext.len() as u64)
            || padding.iter().any(|b| *b != 0)
        {
            return Err(Error::BadRequest);
        }
        Ok(signed)
    }
}
