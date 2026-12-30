//! Opening the envelope a control travels in, with each token its signer may have used.

use std::cell::Cell;

use hf_crypto::envelope::{Opener, PrekeySecret, TagKey};
use hf_crypto::kdf::signed_hash;
use hf_proto::Error as ProtoError;
use hf_proto::common::{Hash32, Id16, PublicKey};
use hf_proto::control::Control;
use hf_proto::envelope::header::Head;
use hf_proto::envelope::manifest::KIND_CONTROL;

use crate::error::Error;

/// Of an `ack`: its encoded `signed-manifest`, and the receipt it brings from another.
pub(crate) struct Signed {
    pub(crate) manifest: Vec<u8>,
    pub(crate) receipt: Option<Vec<u8>>,
}

/// Who signed, the envelope's transfer id and hash, the control, the token that tagged it and [`Signed`].
pub(super) type Opened = (PublicKey, (Id16, Hash32), Control, [u8; 16], Option<Signed>);

/// [`Opened`] without the token.
type Untagged = (PublicKey, (Id16, Hash32), Control, Option<Signed>);

/// [`open_control`] with each token the signer may have used, and the one that did it.
pub(super) fn open_any(
    bytes: &[u8],
    ring: &[(u64, PrekeySecret)],
    own: &Id16,
    tokens_of: impl Fn(&PublicKey) -> Vec<[u8; 16]>,
    now: u64,
) -> Result<Opened, Error> {
    let mut nth = 0;
    loop {
        let (used, more) = (Cell::new([0; 16]), Cell::new(false));
        let nth_of = |sender: &PublicKey| {
            let tokens = tokens_of(sender);
            more.set(tokens.len() > nth + 1);
            let token = tokens.get(nth).copied()?;
            used.set(token);
            Some(token)
        };
        match open_control(bytes, ring, own, nth_of, now) {
            Ok((sender, id, control, signed)) => {
                return Ok((sender, id, control, used.get(), signed));
            }
            Err(error) if !more.get() => return Err(error),
            Err(_) => nth += 1,
        }
    }
}

/// The control map in `bytes`, who signed it and its envelope's transfer id, when `token_of` knows the signer.
fn open_control(
    bytes: &[u8],
    ring: &[(u64, PrekeySecret)],
    own: &Id16,
    token_of: impl Fn(&PublicKey) -> Option<[u8; 16]>,
    now: u64,
) -> Result<Untagged, Error> {
    let head = Head::receive(bytes)?;
    let prekey = ring
        .iter()
        .find(|(created, _)| *created == head.header.prekey_created)
        .map(|(_, secret)| secret)
        .ok_or(ProtoError::Rejected)?;
    let opener = Opener::open(&head, prekey, own, now, |manifest| {
        if manifest.kind != KIND_CONTROL {
            return None;
        }
        Some(TagKey::Token(token_of(&manifest.sender)?))
    })?;
    let manifest = opener.manifest();
    let map = manifest.control.as_deref().ok_or(ProtoError::Rejected)?;
    let control = Control::decode(map)?;
    let id = (manifest.transfer_id, signed_hash(manifest.signed()));
    let signed = match &control {
        Control::Ack(ack) => Some(Signed {
            manifest: manifest.signed().encode(),
            receipt: ack.receipt.clone(),
        }),
        _ => None,
    };
    Ok((manifest.sender, id, control, signed))
}
