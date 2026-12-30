//! Sealing a note (wire.md §4.8): a kind-3 envelope with its note at manifest key 15.

use hf_proto::envelope::manifest::KIND_NOTE;
use hf_proto::envelope::note::Note;

use super::age_io;
use super::seal::{Seal, Sealed, base, head, times};
use crate::Error;
use crate::random;

/// Seals a kind-3 envelope carrying `note` (§4.8): a head with no chunks and `padded_size` 0.
///
/// # Errors
/// `Rejected` when the prekey's recipient does not parse; `BadRequest` when the note breaks §4.8 or the
/// times break §4.6 step 6; `Internal` when the generator or age fails.
#[allow(clippy::needless_pass_by_value)] // the card's signature takes the note by value
pub fn seal_note(seal: &Seal<'_>, note: Note) -> Result<Sealed, Error> {
    times(seal)?;
    let to = age_io::recipient(&seal.to.recipient)?;
    let encoded = note.encode();
    Note::decode(&encoded).map_err(|_| Error::BadRequest)?;
    let mut manifest = base(seal, random::bytes()?, KIND_NOTE, 0);
    manifest.note = Some(encoded);
    head(seal, &to, manifest)
}
