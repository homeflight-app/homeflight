//! Control messages (wire.md §7): the maps carried at manifest key 14 of a kind-2 envelope, and the answer
//! to an unknown payload kind or control type (§7.3).
//!
//! Byte layouts and structural limits only. Who may send which type, and what a receiver does with it, is
//! decided outside this crate. The maps of types 15 and 21 are those of [`crate::identity`].
//! Wake tokens (§11) are decoded by [`crate::push`] and kept as their encoded bytes.

mod device;
mod dispatch;
mod prefs;
mod push;
mod transfer;

pub use device::{CardUpdate, FolderEntry, Folders, Guardians, Revoked};
pub use dispatch::{Control, unknown_answer};
pub use prefs::ReceivePrefs;
pub use push::{PushRegistration, WakeNotice, WakeTokens};
pub use transfer::{Ack, Cancel, ChunkRetry, Decline, ErrorMsg, ResendRequest, Unsupported};

use crate::Error;
use crate::cbor::{Reader, write_array_head};
use crate::common::{Ext, read_map, require};
use crate::pairing::enumerated;

/// Reads a control map of type `ty` (key 1): `field` reads the other known keys as in [`read_map`]. Fails
/// unless key 1 is `ty` and every key of `required` (bit `k` for key `k`; key 1 is added) is present.
fn read_control<'b>(
    r: &mut Reader<'b>,
    ty: u64,
    required: u64,
    ext: &mut Ext,
    mut field: impl FnMut(u64, &mut Reader<'b>) -> Result<bool, Error>,
) -> Result<(), Error> {
    let mut seen = 0u64;
    read_map(r, None, ext, |key, r| {
        let known = if key == 1 {
            if r.uint()? != ty {
                return Err(Error::BadRequest);
            }
            true
        } else {
            field(key, r)?
        };
        if known {
            seen |= 1 << key;
        }
        Ok(known)
    })?;
    require(seen, required | 0b10)
}

/// An encoded `wake-token` (§11.2), decoded as a [`crate::push::WakeToken`] of at most `WAKE_TOKEN_MAX`
/// bytes and kept as received.
pub(crate) fn read_wake_token(r: &mut Reader<'_>) -> Result<Vec<u8>, Error> {
    let start = r.position();
    crate::push::read_wake_token(r)?;
    Ok(r.input()[start..r.position()].to_vec())
}

/// Writes an array of items already encoded.
fn write_raw_items(out: &mut Vec<u8>, items: &[Vec<u8>]) {
    write_array_head(out, items.len());
    for i in items {
        out.extend_from_slice(i);
    }
}
