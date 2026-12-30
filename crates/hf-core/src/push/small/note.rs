//! A link or a text that the extension takes. On the disk it is sealed, as in the history.

use hf_crypto::kdf::signed_hash;
use hf_proto::common::Verified;
use hf_proto::envelope::header::Head;
use hf_proto::envelope::manifest::{KIND_FILES, KIND_NOTE, Manifest};
use hf_proto::envelope::note::Note;

use super::{Arrived, Fetched, Wanted, leave};
use crate::api::Core;
use crate::error::Error;
use crate::notes::{self, NoteRecord};
use crate::permissions::Verdict;
use crate::receive;
use crate::replies::Finished;
use crate::state::{self, State};
use crate::transfers::{Context, Transfers};
use crate::vault::{self, KeyVault};

/// Whether `head` is of what its sender may write now. A note is kept here, before it is remembered as
/// received: from then on its sender is told that it arrived, and nobody else has it.
pub(super) fn takes(
    head: &[u8],
    wanted: &Wanted<'_>,
    ctx: &Context<'_>,
    active: &Transfers<'_>,
    out: &mut Fetched,
) -> Result<bool, Error> {
    let Ok(opener) = Head::receive(head)
        .map_err(Error::from)
        .and_then(|head| receive::open_head(&head, ctx))
    else {
        return Ok(false);
    };
    let manifest = opener.manifest();
    if !matches!(ctx.verdict(manifest), Verdict::Accept(_)) {
        return Ok(false);
    }
    if manifest.kind != KIND_NOTE {
        return Ok(manifest.kind == KIND_FILES);
    }
    // What is shown names the one the notice is of.
    if (manifest.transfer_id, manifest.sender) != (wanted.transfer, wanted.sender) {
        return Ok(false);
    }
    if active.finished(&wanted.transfer).is_none() {
        out.note = keep(wanted, manifest)?;
    }
    Ok(true)
}

/// Leaves the note of `manifest` for the app; `None` for one of a type this version does not know.
fn keep(wanted: &Wanted<'_>, manifest: &Verified<Manifest>) -> Result<Option<NoteRecord>, Error> {
    let note = Note::decode(manifest.note.as_deref().unwrap_or_default())?;
    if matches!(note, Note::Unknown { .. }) {
        return Ok(None);
    }
    let note = notes::received(note);
    let sealed = vault::seal(wanted.vault, &serde_json::to_vec(&note)?)?;
    let arrived = Arrived {
        transfer: manifest.transfer_id,
        sender: manifest.sender,
        manifest_hash: signed_hash(manifest.signed()),
        at: state::now(),
        dir: std::path::PathBuf::new(),
        names: Vec::new(),
        bytes: note.bytes(),
        speed: None,
        note: Some(hex::encode(sealed)),
    };
    leave(wanted.home, &arrived)?;
    Ok(Some(note))
}

fn read(vault: &dyn KeyVault, sealed: &str) -> Result<NoteRecord, Error> {
    let plain = vault::open(vault, &hex::decode(sealed)?)?;
    Ok(serde_json::from_slice(&plain)?)
}

impl Core {
    /// Lists the note that [`keep`] left. One that does not open is lost.
    pub(super) fn take_note(&self, state: &State, sealed: &str, finished: &Finished) {
        if let Ok(note) = read(self.inner.options.vault.as_ref(), sealed) {
            receive::told_before(self, state, finished, note);
        }
    }
}
