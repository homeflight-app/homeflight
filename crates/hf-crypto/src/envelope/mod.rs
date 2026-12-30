//! The age envelope (wire.md §4): sealing a transfer for a recipient's prekey ([`Sealer`],
//! [`ResendSealer`], [`seal_control`], [`seal_note`]) and opening it ([`Opener`]).
//!
//! Streaming: the sealer encrypts the body as its bytes arrive and hands each chunk object to a sink a
//! 64 KiB segment at a time; the head comes last, once every chunk hash is known. The opener takes one
//! chunk object at a time and decrypts it a segment at a time into a [`ChunkSink`], which commits it only
//! once every check passed. Neither side holds a whole chunk: beyond the caller's buffers each holds one
//! segment and age's state, plus the manifest (at most 3 MiB) while a head is sealed or opened, so that an
//! iOS notification extension (about 24 MiB) can open a kind-1 transfer. I/O stays with the caller.
//!
//! After an error that left state behind, a [`Sealer`] or [`Opener`] returns that error on every later
//! call. A chunk the opener refuses leaves nothing behind and can be given again (`chunk-retry`).

mod age_io;
mod body;
mod hold;
mod note;
mod open;
mod resend;
mod seal;

use std::str::FromStr;

use age::secrecy::SecretString;
use hf_proto::common::{Id16, SendToken};

pub use hold::{open_hold, seal_hold};
pub use note::seal_note;
pub use open::{ChunkSink, Opener};
pub use resend::ResendSealer;
pub use seal::{FileMeta, Seal, Sealed, Sealer, seal_control};

use crate::Error;
use crate::kdf::Tag;
use crate::tags::sender_tag;

/// The private half of a prekey: an `age::pq` identity (§3.2). Not `Clone`; `Debug` shows nothing.
pub struct PrekeySecret(age::pq::Identity);

impl PrekeySecret {
    /// A new prekey from the operating system's generator.
    #[must_use]
    pub fn generate() -> Self {
        PrekeySecret(age::pq::Identity::generate())
    }

    /// The prekey from its `AGE-SECRET-KEY-PQ-1…` string, as kept by the platform key store.
    ///
    /// # Errors
    /// `BadRequest` when the string is not an `age::pq` identity.
    pub fn from_secret(secret: &str) -> Result<Self, Error> {
        age::pq::Identity::from_str(secret)
            .map(PrekeySecret)
            .map_err(|_| Error::BadRequest)
    }

    /// The secret string, for the platform key store only.
    #[must_use]
    pub fn to_secret(&self) -> SecretString {
        self.0.to_string()
    }

    /// The `age::pq` recipient string that goes in the signed prekey (§3.2 key 3).
    #[must_use]
    pub fn recipient(&self) -> String {
        self.0.to_public().to_string()
    }
}

impl core::fmt::Debug for PrekeySecret {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("PrekeySecret(..)")
    }
}

/// What keys the sender tag of one relation (§4.2): the send token the receiver issued to it (or the
/// receiver's self token).
#[derive(Clone, Copy)]
pub enum TagKey {
    /// A send token or the self token.
    Token(SendToken),
}

impl TagKey {
    /// The sender tag of `transfer_id` under this key.
    #[must_use]
    pub fn tag(&self, transfer_id: &Id16) -> Tag {
        match self {
            TagKey::Token(token) => sender_tag(token, transfer_id),
        }
    }
}

impl core::fmt::Debug for TagKey {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("TagKey(..)")
    }
}
