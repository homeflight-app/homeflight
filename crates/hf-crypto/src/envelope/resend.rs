//! Resending a transfer to a newer prekey (wire.md §4.7).

use hf_proto::common::PublicKey;
use hf_proto::envelope::manifest::{KIND_FILES, Manifest};

use super::seal::{FileMeta, Seal, Sealed, Sealer};
use crate::Error;
use crate::ids::device_id;

/// Seals resend `resend` (from 1) of a transfer to the newer prekey of a `resend-request` (§4.7 rule 3),
/// re-sealing from the original files: same transfer id, files and folder as the manifest sent last, new
/// chunk keys and hashes, a new manifest. Used like a [`Sealer`].
pub struct ResendSealer<'a>(Sealer<'a>);

impl<'a> ResendSealer<'a> {
    /// `requester` is the verified signer of the `resend-request`; `last` the manifest this sender sent
    /// last for the transfer ([`Sealed::manifest`]). The files written must be the original ones: their
    /// hashes are checked against `last` at [`ResendSealer::finish`].
    ///
    /// # Errors
    /// `Rejected` unless `requester` is the identity `last` was addressed to and owns the prekey of `seal`
    /// (§4.7 rule 5); `BadRequest` when `resend` is 0, `last` is not a kind-1 manifest, or the prekey of
    /// `seal` is not later than `last`'s; otherwise as [`Sealer::files`].
    pub fn new(
        seal: Seal<'a>,
        requester: &PublicKey,
        last: &Manifest,
        resend: u64,
    ) -> Result<Self, Error> {
        if device_id(requester) != last.recipient || seal.to.identity != *requester {
            return Err(Error::Rejected);
        }
        let files = last.files.as_ref().filter(|_| last.kind == KIND_FILES);
        let Some(files) = files.filter(|_| resend > 0 && seal.to.created > last.prekey_created)
        else {
            return Err(Error::BadRequest);
        };
        let meta = files
            .iter()
            .map(|f| FileMeta {
                name: f.name.clone(),
                size: f.size,
                media_type: f.media_type.clone(),
                modified: f.modified,
            })
            .collect();
        let mut sealer = Sealer::new(seal, meta, last.folder_id, last.transfer_id, resend)?;
        sealer.expected = Some(files.iter().map(|f| f.hash).collect());
        Ok(ResendSealer(sealer))
    }

    /// As [`Sealer::write`].
    ///
    /// # Errors
    /// As [`Sealer::write`].
    pub fn write(
        &mut self,
        data: &[u8],
        sink: &mut impl FnMut(u64, &[u8]) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.0.write(data, sink)
    }

    /// As [`Sealer::finish`].
    ///
    /// # Errors
    /// As [`Sealer::finish`].
    pub fn finish(
        self,
        sink: &mut impl FnMut(u64, &[u8]) -> Result<(), Error>,
    ) -> Result<Sealed, Error> {
        self.0.finish(sink)
    }
}
