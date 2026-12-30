//! A note is a head with no chunks (wire.md §4.8): finished as soon as it opens, in no folder.

use std::path::PathBuf;
use std::time::Instant;

use hf_crypto::envelope::Opener;
use hf_crypto::kdf::signed_hash;
use hf_proto::Error as ProtoError;
use hf_proto::envelope::note::Note;

use super::{Outcome, Transfers};
use crate::control::Reply;
use crate::error::Error;
use crate::replies::{Answer, Finished};
use crate::state;

impl Transfers<'_> {
    /// Remembers an opened note and queues its `ack`. A note of an unknown type is dropped and
    /// answered `unsupported`.
    pub(super) fn note(
        &mut self,
        opener: &Opener<'_>,
        pipe: bool,
        now: Instant,
    ) -> Result<Outcome, Error> {
        let manifest = opener.manifest();
        let map = manifest.note.as_deref().ok_or(ProtoError::Rejected)?;
        let note = Note::decode(map)?;
        if let Note::Unknown { ty, .. } = note {
            let reply = Reply::Unsupported {
                transfer: manifest.transfer_id,
                what: ty,
            };
            let to = manifest.sender;
            self.answers.push(Answer { to, pipe, reply });
            return Ok(Outcome::Idle);
        }
        let finished = Finished {
            transfer: manifest.transfer_id,
            sender: manifest.sender,
            manifest_hash: signed_hash(manifest.signed()),
            at: state::now(),
            dir: PathBuf::new(),
        };
        self.remember(&finished, pipe, now);
        // It travels in the outcome: the next finished transfer must not report it again.
        let _ = self.received.take_fresh();
        Ok(Outcome::Note { finished, note })
    }
}
