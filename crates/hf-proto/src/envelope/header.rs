//! The clear header and the head of object 0 (wire.md §4.1).

use crate::Error;
use crate::cbor::Reader;
use crate::common::{Ext, Hash32, Id16, MapWriter, Message, codec, read_map, require};
use crate::envelope::chunk::chunk_count;
use crate::limits::HEAD_MAX;

/// The only suite of version 1: `age::pq` + Ed25519 + BLAKE3 + Padmé.
pub const SUITE_V1: u64 = 1;

/// `envelope-header`. Decoding fails with `UnsupportedVersion` for a suite other than 1, and with
/// `BadRequest` for the reserved key 7 or a `chunk_count` other than `ceil(padded_size / 16 MiB)` (at most
/// 16384, §4.4 and §13).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnvelopeHeader {
    /// Key 2: random per transfer.
    pub transfer_id: Id16,
    /// Key 3: body length after padding; 0 for kind 2.
    pub padded_size: u64,
    /// Key 4: `created` of the recipient prekey the envelope was sealed to.
    pub prekey_created: u64,
    /// Key 5: chunk count N; 0 for kind 2.
    pub chunk_count: u64,
    /// Key 6: sender tag (§4.2).
    pub sender_tag: Hash32,
    /// `crit` and unknown keys.
    pub ext: Ext,
}

const HEADER_KEYS: [u64; 6] = [1, 2, 3, 4, 5, 6];

impl Message for EnvelopeHeader {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let mut h = EnvelopeHeader::default();
        let mut seen = 0u64;
        let mut suite = 0;
        read_map(r, Some(&HEADER_KEYS), &mut h.ext, |key, r| {
            match key {
                1 => suite = r.uint()?,
                2 => h.transfer_id = r.fixed()?,
                3 => h.padded_size = r.uint()?,
                4 => h.prekey_created = r.time()?,
                5 => h.chunk_count = r.uint()?,
                6 => h.sender_tag = r.fixed()?,
                7 => return Err(Error::BadRequest),
                _ => return Ok(false),
            }
            seen |= 1 << key;
            Ok(true)
        })?;
        require(seen, 0b111_1110)?;
        if suite != SUITE_V1 {
            return Err(Error::UnsupportedVersion);
        }
        if chunk_count(h.padded_size).map_err(|_| Error::BadRequest)? != h.chunk_count {
            return Err(Error::BadRequest);
        }
        Ok(h)
    }

    fn write(&self, out: &mut Vec<u8>) {
        MapWriter::default()
            .uint(1, SUITE_V1)
            .bytes(2, &self.transfer_id)
            .uint(3, self.padded_size)
            .uint(4, self.prekey_created)
            .uint(5, self.chunk_count)
            .bytes(6, &self.sender_tag)
            .finish(&self.ext, out);
    }
}

codec!(EnvelopeHeader, HEAD_MAX);

/// `head = {1: envelope-header, 2: manifest age object}`, object 0 of a transfer (§4.1).
///
/// `Head::decode` returns the §12 code of the failed rule: relays and holders use it and answer with that
/// code. A receiving device uses [`Head::receive`], which does not tell which check failed (§4.6). The age
/// object's length against the manifest limit is checked by `hf-crypto`, which parses the age header.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Head {
    /// Key 1.
    pub header: EnvelopeHeader,
    /// Key 2: the age object holding the padded signed manifest (§4.3).
    pub manifest: Vec<u8>,
    /// `crit` and unknown keys.
    pub ext: Ext,
}

impl Message for Head {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let mut head = Head::default();
        let mut seen = 0u64;
        read_map(r, Some(&[1, 2]), &mut head.ext, |key, r| {
            match key {
                1 => head.header = EnvelopeHeader::read(r)?,
                2 => head.manifest = r.bytes(1, HEAD_MAX)?.to_vec(),
                _ => return Ok(false),
            }
            seen |= 1 << key;
            Ok(true)
        })?;
        require(seen, 0b110)?;
        Ok(head)
    }

    fn write(&self, out: &mut Vec<u8>) {
        MapWriter::default()
            .field(1, |o| self.header.write(o))
            .bytes(2, &self.manifest)
            .finish(&self.ext, out);
    }
}

codec!(Head, HEAD_MAX);

impl Head {
    /// Step 1 of §4.6 on a receiving device: [`Head::decode`] with every failure turned into `Rejected`.
    ///
    /// # Errors
    /// `Rejected` on any failure.
    pub fn receive(bytes: &[u8]) -> Result<Self, Error> {
        Self::decode(bytes).map_err(|_| Error::Rejected)
    }
}
