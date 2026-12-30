//! Body layout and chunks (wire.md §4.4) and the object framing of §6.1 and §6.2.

use crate::Error;
use crate::cbor::Reader;
use crate::common::{Ext, Id16, MapWriter, Message, codec, read_map, require};
use crate::limits::{
    CHUNK_OBJECT_MAX, CHUNK_SIZE, CHUNKS_PER_TRANSFER, HEAD_MAX, OBJECT_HEADER_MAX,
};

/// `N = ceil(padded_size / 16 MiB)`, the number of chunks of a body.
///
/// # Errors
/// `Rejected` when it is above 16384 (§4.3).
pub fn chunk_count(padded_size: u64) -> Result<u64, Error> {
    let n = padded_size.div_ceil(CHUNK_SIZE);
    if n > CHUNKS_PER_TRANSFER {
        Err(Error::Rejected)
    } else {
        Ok(n)
    }
}

/// The plaintext length of chunk `index` (1-based) of a body of `padded_size` bytes: 16 MiB, or what is
/// left for the last chunk. `None` when there is no such chunk.
#[must_use]
pub fn chunk_len(padded_size: u64, index: u64) -> Option<u64> {
    let start = index.checked_sub(1)?.checked_mul(CHUNK_SIZE)?;
    let left = padded_size.checked_sub(start).filter(|l| *l > 0)?;
    Some(left.min(CHUNK_SIZE))
}

/// The largest length object `n` may declare: 4 MiB for the head, 16 MiB + 16 KiB for a chunk (§6.1).
#[must_use]
pub fn object_max(n: u64) -> u64 {
    if n == 0 { HEAD_MAX } else { CHUNK_OBJECT_MAX }
}

/// `object-header`: framing of one object on an iroh stream or a holder pull (§6.2). Decoding fails with
/// `BadRequest` for an index above 16384 and with `TooLarge` when the declared length is above
/// [`object_max`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ObjectHeader {
    /// Key 1.
    pub transfer_id: Id16,
    /// Key 2: object index, 0 for the head.
    pub n: u64,
    /// Key 3: length of the object bytes that follow.
    pub length: u64,
    /// Unknown keys.
    pub ext: Ext,
}

impl Message for ObjectHeader {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let mut h = ObjectHeader::default();
        let mut seen = 0u64;
        read_map(r, None, &mut h.ext, |key, r| {
            match key {
                1 => h.transfer_id = r.fixed()?,
                2 => h.n = r.uint()?,
                3 => h.length = r.uint()?,
                _ => return Ok(false),
            }
            seen |= 1 << key;
            Ok(true)
        })?;
        require(seen, 0b1110)?;
        if h.n > CHUNKS_PER_TRANSFER {
            return Err(Error::BadRequest);
        }
        if h.length > object_max(h.n) {
            return Err(Error::TooLarge);
        }
        Ok(h)
    }

    fn write(&self, out: &mut Vec<u8>) {
        MapWriter::default()
            .bytes(1, &self.transfer_id)
            .uint(2, self.n)
            .uint(3, self.length)
            .finish(&self.ext, out);
    }
}

codec!(ObjectHeader, OBJECT_HEADER_MAX);

/// `pull-request`: a device asks a holder for what it holds for it (§6.2).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PullRequest {
    /// Key 1: the device asking.
    pub device_id: Id16,
    /// Unknown keys.
    pub ext: Ext,
}

impl Message for PullRequest {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let mut p = PullRequest::default();
        let mut seen = 0u64;
        read_map(r, None, &mut p.ext, |key, r| {
            if key != 1 {
                return Ok(false);
            }
            p.device_id = r.fixed()?;
            seen = 1;
            Ok(true)
        })?;
        require(seen, 1)?;
        Ok(p)
    }

    fn write(&self, out: &mut Vec<u8>) {
        MapWriter::default()
            .bytes(1, &self.device_id)
            .finish(&self.ext, out);
    }
}

codec!(PullRequest, OBJECT_HEADER_MAX);

/// `pull-done`: end of a holder pull (§6.2).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PullDone {
    /// Key 1: number of objects sent on unidirectional streams.
    pub objects: u64,
    /// Unknown keys.
    pub ext: Ext,
}

impl Message for PullDone {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let mut p = PullDone::default();
        let mut seen = 0u64;
        read_map(r, None, &mut p.ext, |key, r| {
            if key != 1 {
                return Ok(false);
            }
            p.objects = r.uint()?;
            seen = 1;
            Ok(true)
        })?;
        require(seen, 1)?;
        Ok(p)
    }

    fn write(&self, out: &mut Vec<u8>) {
        MapWriter::default()
            .uint(1, self.objects)
            .finish(&self.ext, out);
    }
}

codec!(PullDone, OBJECT_HEADER_MAX);
