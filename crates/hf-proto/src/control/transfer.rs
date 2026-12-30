//! Control messages about one transfer (wire.md §7.2 types 1 to 6 and 16): key 2 names the transfer.

use super::{enumerated, read_control};
use crate::Error;
use crate::cbor::{Reader, write_array_head, write_uint};
use crate::common::{Ext, Hash32, Id16, MapWriter, Message, Signed, codec};
use crate::identity::prekey::{Prekey, SignedPrekey};
use crate::limits::MANIFEST_PLAINTEXT_MAX as MAX;
use crate::limits::{CHUNK_RETRIES, CHUNK_RETRY_INDEXES, CHUNKS_PER_TRANSFER};

/// Control type of `ack`.
pub const TYPE_ACK: u64 = 1;
/// Control type of `decline`.
pub const TYPE_DECLINE: u64 = 2;
/// Control type of `resend-request`.
pub const TYPE_RESEND_REQUEST: u64 = 3;
/// Control type of `chunk-retry`.
pub const TYPE_CHUNK_RETRY: u64 = 4;
/// Control type of `cancel`.
pub const TYPE_CANCEL: u64 = 5;
/// Control type of `unsupported`.
pub const TYPE_UNSUPPORTED: u64 = 6;
/// Control type of `error`.
pub const TYPE_ERROR: u64 = 16;

/// `ack`: every chunk of a transfer verified and written.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ack {
    /// Key 2: the transfer acknowledged.
    pub transfer: Id16,
    /// Key 3: BLAKE3 of the signed manifest acknowledged (§2.3 rule 5).
    pub manifest_hash: Hash32,
    /// Key 4: received at.
    pub received: u64,
    /// Key 5: from a guardian, the encoded `signed-manifest` of the `ack` its hold's target sent it. Not
    /// decoded here: one that is no good leaves the rest as it is.
    pub receipt: Option<Vec<u8>>,
    /// Unknown keys.
    pub ext: Ext,
}

impl Message for Ack {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let mut m = Ack::default();
        read_control(r, TYPE_ACK, 0b1_1100, &mut m.ext, |key, r| {
            match key {
                2 => m.transfer = r.fixed()?,
                3 => m.manifest_hash = r.fixed()?,
                4 => m.received = r.time()?,
                5 => m.receipt = Some(r.bytes(0, MAX)?.to_vec()),
                _ => return Ok(false),
            }
            Ok(true)
        })?;
        Ok(m)
    }

    fn write(&self, out: &mut Vec<u8>) {
        let mut w = MapWriter::default();
        w.uint(1, TYPE_ACK)
            .bytes(2, &self.transfer)
            .bytes(3, &self.manifest_hash)
            .uint(4, self.received);
        if let Some(receipt) = &self.receipt {
            w.bytes(5, receipt);
        }
        w.finish(&self.ext, out);
    }
}

codec!(Ack, MAX);

/// A control map `{1: type, 2: transfer, 3: uint}` whose key 3 is checked by `check`.
macro_rules! transfer_code {
    ($(#[$doc:meta])* $t:ident, $ty:expr, $field:ident: $ft:ty, $fdoc:literal, $read:expr, $write:expr) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub struct $t {
            /// Key 2: the transfer.
            pub transfer: Id16,
            #[doc = $fdoc]
            pub $field: $ft,
            /// Unknown keys.
            pub ext: Ext,
        }

        impl Message for $t {
            fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
                let (mut transfer, mut value, mut ext) = (Id16::default(), None, Ext::default());
                read_control(r, $ty, 0b1100, &mut ext, |key, r| {
                    match key {
                        2 => transfer = r.fixed()?,
                        3 => value = Some($read(r)?),
                        _ => return Ok(false),
                    }
                    Ok(true)
                })?;
                let $field = value.ok_or(Error::BadRequest)?;
                Ok($t { transfer, $field, ext })
            }

            fn write(&self, out: &mut Vec<u8>) {
                MapWriter::default()
                    .uint(1, $ty)
                    .bytes(2, &self.transfer)
                    .uint(3, $write(self.$field))
                    .finish(&self.ext, out);
            }
        }

        codec!($t, MAX);
    };
}

transfer_code!(
    /// `decline`: the receiver refuses a transfer.
    Decline, TYPE_DECLINE, reason: u64,
    "Key 3: 1 by user, 2 blocked, 3 no space, 4 quota, 5 too big; any other value is kept as received.",
    Reader::uint, |v| v
);

transfer_code!(
    /// `cancel`: the sender withdraws a transfer.
    Cancel, TYPE_CANCEL, reason: u64,
    "Key 3: 1 by user, 2 expired, 3 corrupt, 4 revoked; any other value is kept as received.",
    Reader::uint, |v| v
);

transfer_code!(
    /// `unsupported`: the answer to an unknown payload kind or control type (§7.3).
    Unsupported, TYPE_UNSUPPORTED, kind_or_type: u64,
    "Key 3: the payload kind or control type not supported.",
    Reader::uint, |v| v
);

transfer_code!(
    /// `error`: an error code of §12 about a transfer. An unknown code is kept as received
    /// ([`Error::Unknown`], §2.2 rule 4).
    ErrorMsg, TYPE_ERROR, code: Error,
    "Key 3: the error code; any other value is kept as received.",
    |r: &mut Reader<'_>| {
        let code = r.uint()?;
        Ok(Error::from_code(code).unwrap_or(Error::Unknown(code)))
    },
    |e: Error| e.code()
);

/// `resend-request`: the receiver asks for a transfer again, sealed to a new prekey (§4.7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResendRequest {
    /// Key 2: the transfer.
    pub transfer: Id16,
    /// Key 3: the receiver's newest signed prekey.
    pub prekey: SignedPrekey,
    /// Key 4: the resend number asked for (1 for the first request).
    pub resend: u64,
    /// Unknown keys.
    pub ext: Ext,
}

/// Reads a `signed-prekey` embedded in another message, at most `CARD_MAX` bytes (§13), checked before
/// it is decoded (by [`Signed`]).
fn read_signed_prekey(r: &mut Reader<'_>) -> Result<SignedPrekey, Error> {
    Signed::<Prekey>::read(r)
}

impl Message for ResendRequest {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let (mut transfer, mut prekey, mut resend) = (Id16::default(), None, 0);
        let mut ext = Ext::default();
        read_control(r, TYPE_RESEND_REQUEST, 0b1_1100, &mut ext, |key, r| {
            match key {
                2 => transfer = r.fixed()?,
                3 => prekey = Some(read_signed_prekey(r)?),
                4 => resend = r.uint()?,
                _ => return Ok(false),
            }
            Ok(true)
        })?;
        let prekey = prekey.ok_or(Error::BadRequest)?;
        Ok(ResendRequest {
            transfer,
            prekey,
            resend,
            ext,
        })
    }

    fn write(&self, out: &mut Vec<u8>) {
        MapWriter::default()
            .uint(1, TYPE_RESEND_REQUEST)
            .bytes(2, &self.transfer)
            .field(3, |o| self.prekey.write(o))
            .uint(4, self.resend)
            .finish(&self.ext, out);
    }
}

codec!(ResendRequest, MAX);

/// `chunk-retry`: chunks to send again (§4.6 step 9).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChunkRetry {
    /// Key 2: the transfer.
    pub transfer: Id16,
    /// Key 3: 1 to 64 chunk indexes, each in 1..=16384 (object 0 is the head, §6.1).
    pub chunks: Vec<u64>,
    /// Key 4: attempt, 1 to 3.
    pub attempt: u64,
    /// Unknown keys.
    pub ext: Ext,
}

fn chunk_index(r: &mut Reader<'_>) -> Result<u64, Error> {
    enumerated(r, 1..=CHUNKS_PER_TRANSFER)
}

impl Message for ChunkRetry {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let mut m = ChunkRetry::default();
        read_control(r, TYPE_CHUNK_RETRY, 0b1_1100, &mut m.ext, |key, r| {
            match key {
                2 => m.transfer = r.fixed()?,
                3 => m.chunks = r.array(1, CHUNK_RETRY_INDEXES, 1, chunk_index)?,
                4 => m.attempt = enumerated(r, 1..=CHUNK_RETRIES)?,
                _ => return Ok(false),
            }
            Ok(true)
        })?;
        Ok(m)
    }

    fn write(&self, out: &mut Vec<u8>) {
        MapWriter::default()
            .uint(1, TYPE_CHUNK_RETRY)
            .bytes(2, &self.transfer)
            .field(3, |o| {
                write_array_head(o, self.chunks.len());
                self.chunks.iter().for_each(|c| write_uint(o, *c));
            })
            .uint(4, self.attempt)
            .finish(&self.ext, out);
    }
}

codec!(ChunkRetry, MAX);
