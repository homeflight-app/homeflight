//! The checks of wire.md §4.6 a receiver makes on a decrypted manifest that need no cryptography: padding
//! (step 3), agreement with the header and the receiver (step 5, without the sender tag) and freshness
//! (step 6). The signature (step 4) and the sender tag are checked with `hf-crypto`.

use super::{KIND_CONTROL, KIND_FILES, KIND_NOTE, Manifest, SignedManifest};
use crate::Error;
use crate::common::{Id16, Unverified};
use crate::envelope::chunk::chunk_count;
use crate::envelope::header::EnvelopeHeader;
use crate::envelope::padme::padme;
use crate::limits::{CLOCK_SKEW_MANIFEST, MAX_WAIT, PREKEY_AGE_MAX};

/// Decodes a manifest plaintext and checks it against the clear `header`, the receiver's `own_device` id
/// and the receiver's clock `now`. Every failure is `Rejected`: the receiver MUST NOT tell which check
/// failed (§4.6). The signature (step 4) is still unchecked, so the manifest comes back [`Unverified`].
///
/// # Errors
/// `Rejected` on any failure.
pub fn open(
    plaintext: &[u8],
    header: &EnvelopeHeader,
    own_device: &Id16,
    now: u64,
) -> Result<Unverified<Manifest>, Error> {
    let signed = SignedManifest::decode_padded(plaintext).map_err(|_| Error::Rejected)?;
    let m = signed.unverified();
    let ok = m.transfer_id == header.transfer_id
        && &m.recipient == own_device
        && m.prekey_created == header.prekey_created
        && kind_matches(m, header).unwrap_or(false)
        && fresh(m, now).unwrap_or(false);
    if ok { Ok(signed) } else { Err(Error::Rejected) }
}

/// Step 5 for each kind (§4.3, §4.6); `None` on an arithmetic overflow. For every kind the header's chunk
/// count must follow from its padded size and key 13, if present, must equal it. Each known kind refuses the
/// fields of the other. An unknown kind passes with nothing about its body checked: the receiver answers it
/// with `unsupported` (§7.3).
fn kind_matches(m: &Manifest, header: &EnvelopeHeader) -> Option<bool> {
    let header_ok = chunk_count(header.padded_size).ok()? == header.chunk_count
        && m.padded_size.is_none_or(|p| p == header.padded_size);
    let body_ok = match m.kind {
        KIND_FILES => m.control.is_none() && m.note.is_none() && files_match(m, header)?,
        KIND_CONTROL => {
            m.control.is_some()
                && m.note.is_none()
                && m.folder_id.is_none()
                && m.files.is_none()
                && m.chunk_size.is_none()
                && m.chunks.is_none()
                && m.padded_size.is_none()
                && header.padded_size == 0
        }
        KIND_NOTE => {
            m.note.is_some()
                && m.control.is_none()
                && m.folder_id.is_none()
                && m.files.is_none()
                && m.chunk_size.is_none()
                && m.chunks.is_none()
                && m.padded_size.is_none()
                && header.padded_size == 0
        }
        _ => true,
    };
    Some(header_ok && body_ok)
}

fn files_match(m: &Manifest, header: &EnvelopeHeader) -> Option<bool> {
    let (files, chunks, padded) = (m.files.as_ref()?, m.chunks.as_ref()?, m.padded_size?);
    m.chunk_size?;
    let total = files
        .iter()
        .try_fold(0u64, |acc, f| acc.checked_add(f.size))?;
    let count = chunk_count(padded).ok()?;
    Some(
        padded == header.padded_size
            && padme(total)? == padded
            && count == header.chunk_count
            && chunks.len() as u64 == count,
    )
}

/// Step 6; `None` on an arithmetic overflow, which makes the manifest invalid (§2.1 rule 5).
fn fresh(m: &Manifest, now: u64) -> Option<bool> {
    Some(
        m.created <= now.checked_add(CLOCK_SKEW_MANIFEST)?
            && now <= m.expires.checked_add(CLOCK_SKEW_MANIFEST)?
            && m.expires <= m.prekey_created.checked_add(PREKEY_AGE_MAX)?
            && m.expires.checked_sub(m.created)? <= MAX_WAIT,
    )
}
