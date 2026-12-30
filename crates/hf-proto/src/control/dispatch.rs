//! Every control type of wire.md §7.2 behind one enum, and the answer to unknown kinds and types (§7.3).

use super::device::{CardUpdate, Folders, Guardians, Revoked};
use super::prefs::ReceivePrefs;
use super::push::{PushRegistration, WakeNotice, WakeTokens};
use super::transfer::{Ack, Cancel, ChunkRetry, Decline, ErrorMsg, ResendRequest, Unsupported};
use crate::Error;
use crate::cbor::{Reader, decode_nested};
use crate::common::{Ext, Message, Verified, read_map};
use crate::envelope::manifest::{KIND_CONTROL, KIND_FILES, KIND_NOTE, Manifest};
use crate::envelope::note::Note;
use crate::identity::contact_view::{RelationSync, TokenRotate};
use crate::limits::{MANIFEST_PLAINTEXT_MAX, MAX_DEPTH};

/// A control map (manifest key 14), by its type at key 1. Large variants are boxed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Control {
    /// Type 1.
    Ack(Ack),
    /// Type 2.
    Decline(Decline),
    /// Type 3.
    ResendRequest(Box<ResendRequest>),
    /// Type 4.
    ChunkRetry(ChunkRetry),
    /// Type 5.
    Cancel(Cancel),
    /// Type 6.
    Unsupported(Unsupported),
    /// Type 7.
    CardUpdate(Box<CardUpdate>),
    /// Type 8.
    WakeTokens(WakeTokens),
    /// Type 10.
    Revoked(Revoked),
    /// Type 13.
    WakeNotice(WakeNotice),
    /// Type 14.
    PushRegistration(PushRegistration),
    /// Type 15.
    RelationSync(Box<RelationSync>),
    /// Type 16.
    Error(ErrorMsg),
    /// Type 19.
    Guardians(Guardians),
    /// Type 21.
    TokenRotate(TokenRotate),
    /// Type 23.
    ReceivePrefs(ReceivePrefs),
    /// Type 24.
    Folders(Folders),
    /// A well-formed map whose type this version does not know (§7.3): the receiver answers it with
    /// `unsupported` and does nothing else. `map` is the map as received.
    Unknown {
        /// Key 1.
        ty: u64,
        /// The encoded map.
        map: Vec<u8>,
    },
}

/// Depth left at manifest key 14 inside a `signed<manifest>`: the signed array and the manifest map each
/// use one level, and the body is one level of embedding (§2.1 rule 4).
const KEY_14_DEPTH: u32 = MAX_DEPTH - 2;

/// Decodes a control map with the depth and embedding budgets it has inside a signed manifest.
fn at_key_14<'b, T>(
    map: &'b [u8],
    read: impl FnOnce(&mut Reader<'b>) -> Result<T, Error>,
) -> Result<T, Error> {
    decode_nested(map, MANIFEST_PLAINTEXT_MAX, KEY_14_DEPTH, 1, read)
}

fn inner<T: Message>(map: &[u8]) -> Result<T, Error> {
    at_key_14(map, T::read)
}

/// Key 1 of a control map, after checking the whole map under §2.1 and §13.
fn control_type(map: &[u8]) -> Result<u64, Error> {
    at_key_14(map, |r| {
        let mut ty = None;
        read_map(r, None, &mut Ext::default(), |key, r| {
            if key != 1 {
                return Ok(false);
            }
            ty = Some(r.uint()?);
            Ok(true)
        })?;
        ty.ok_or(Error::BadRequest)
    })
}

impl Control {
    /// Decodes a control map. The type is read from key 1; a known type is then decoded by its message,
    /// and an unknown one gives [`Control::Unknown`]. The map is decoded as manifest key 14 of a
    /// `signed<manifest>`: 14 levels of depth and 3 of embedding are left (§13).
    ///
    /// # Errors
    /// The §12 error of the first rule the map breaks: `BadRequest` for a map without key 1, or one that
    /// is malformed or breaks the schema of its type.
    pub fn decode(map: &[u8]) -> Result<Self, Error> {
        let b = map;
        Ok(match control_type(map)? {
            1 => Control::Ack(inner(b)?),
            2 => Control::Decline(inner(b)?),
            3 => Control::ResendRequest(Box::new(inner(b)?)),
            4 => Control::ChunkRetry(inner(b)?),
            5 => Control::Cancel(inner(b)?),
            6 => Control::Unsupported(inner(b)?),
            7 => Control::CardUpdate(Box::new(inner(b)?)),
            8 => Control::WakeTokens(inner(b)?),
            10 => Control::Revoked(inner(b)?),
            13 => Control::WakeNotice(inner(b)?),
            14 => Control::PushRegistration(inner(b)?),
            15 => Control::RelationSync(Box::new(inner(b)?)),
            16 => Control::Error(inner(b)?),
            19 => Control::Guardians(inner(b)?),
            21 => Control::TokenRotate(inner(b)?),
            23 => Control::ReceivePrefs(inner(b)?),
            24 => Control::Folders(inner(b)?),
            ty => Control::Unknown {
                ty,
                map: b.to_vec(),
            },
        })
    }

    /// The deterministic encoding; an unknown map is written back as received.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Control::Ack(m) => m.encode(),
            Control::Decline(m) => m.encode(),
            Control::ResendRequest(m) => m.encode(),
            Control::ChunkRetry(m) => m.encode(),
            Control::Cancel(m) => m.encode(),
            Control::Unsupported(m) => m.encode(),
            Control::CardUpdate(m) => m.encode(),
            Control::WakeTokens(m) => m.encode(),
            Control::Revoked(m) => m.encode(),
            Control::WakeNotice(m) => m.encode(),
            Control::PushRegistration(m) => m.encode(),
            Control::RelationSync(m) => m.encode(),
            Control::Error(m) => m.encode(),
            Control::Guardians(m) => m.encode(),
            Control::TokenRotate(m) => m.encode(),
            Control::ReceivePrefs(m) => m.encode(),
            Control::Folders(m) => m.encode(),
            Control::Unknown { map, .. } => map.clone(),
        }
    }
}

/// What a receiver answers to a verified manifest under §7.3: `unsupported` naming its kind when the kind
/// is unknown, naming the control type when a kind-2 map has an unknown type, or naming the note type when
/// a kind-3 note has one (§4.8); `None` otherwise. The answer refers to the manifest's own transfer. A
/// known type, `unsupported` and `error` included, never gets one.
///
/// # Errors
/// As [`Control::decode`] for a kind-2 manifest, as [`Note::decode`] for a kind-3 note, and `BadRequest`
/// when it has no map of its kind.
pub fn unknown_answer(manifest: &Verified<Manifest>) -> Result<Option<Unsupported>, Error> {
    let kind_or_type = match manifest.kind {
        KIND_FILES => return Ok(None),
        KIND_CONTROL => {
            let map = manifest.control.as_deref().ok_or(Error::BadRequest)?;
            match Control::decode(map)? {
                Control::Unknown { ty, .. } => ty,
                _ => return Ok(None),
            }
        }
        KIND_NOTE => {
            let map = manifest.note.as_deref().ok_or(Error::BadRequest)?;
            match Note::decode(map)? {
                Note::Unknown { ty, .. } => ty,
                Note::Text { .. } | Note::Link { .. } => return Ok(None),
            }
        }
        kind => kind,
    };
    Ok(Some(Unsupported {
        transfer: manifest.transfer_id,
        kind_or_type,
        ext: Ext::default(),
    }))
}
