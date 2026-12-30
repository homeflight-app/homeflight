//! Wake tokens sealed to the `hf-push` keys (wire.md §11.1, §11.2) and opened by `hf-push` (§11.3 rule 1).
//!
//! A wake body is an age object with one X25519 recipient, the `hf-push` key the device chose from a
//! verified key list ([`crate::verify::push_keys`]). age marks its X25519 recipients deprecated in favour of
//! `age::pq`; §11.2 names X25519 for this sealed box, whose content is short-lived, so this module allows it.

#![allow(deprecated)]

use std::io::{Read, Write};
use std::iter;
use std::str::FromStr;

use hf_proto::common::{Ext, Verified};
use hf_proto::limits::{RELATION_WAKE_TOKEN_LIFE, SELF_WAKE_TOKEN_LIFE, WAKE_TOKEN_MAX};
use hf_proto::push::{PushKey, PushKeys, PushOutcome, PushRequest, WakeBody, WakeScope, WakeToken};
use zeroize::Zeroizing;

use crate::Error;

/// The key a device seals to: the one with the highest id whose `not after` has not passed (§11.1).
#[must_use]
pub fn current_key(keys: &Verified<PushKeys>, now: u64) -> Option<&PushKey> {
    keys.keys
        .iter()
        .filter(|k| now <= k.not_after)
        .max_by_key(|k| k.key_id)
}

/// `body` sealed to the current key of `keys` as a `wake-token` (§11.2 rules 2 and 3), its key 2 a copy of
/// the body's `expires`.
///
/// # Errors
/// `BadRequest` when `expires` is more than the scope's life (24 hours for a relation, 7 days for the
/// device itself) after `minted`, which `hf-push` would answer with outcome 6; `Expired` when every key is
/// past its `not after`; `Rejected` when its recipient is not an age X25519 recipient; `TooLarge` when the
/// sealed body passes the wake-token limit.
pub fn seal_wake_token(
    keys: &Verified<PushKeys>,
    body: &WakeBody,
    now: u64,
) -> Result<WakeToken, Error> {
    let life = match body.scope {
        WakeScope::Relation { .. } => RELATION_WAKE_TOKEN_LIFE,
        WakeScope::SelfToken => SELF_WAKE_TOKEN_LIFE,
    };
    if body
        .minted
        .checked_add(life)
        .is_none_or(|last| body.expires > last)
    {
        return Err(Error::BadRequest);
    }
    let key = current_key(keys, now).ok_or(Error::Expired)?;
    let to = age::x25519::Recipient::from_str(&key.recipient).map_err(|_| Error::Rejected)?;
    let encryptor = age::Encryptor::with_recipients(iter::once(&to as &dyn age::Recipient))
        .map_err(|_| Error::Internal)?;
    let mut sealed = Vec::new();
    let mut w = encryptor
        .wrap_output(&mut sealed)
        .map_err(|_| Error::Internal)?;
    w.write_all(&body.encode()).map_err(|_| Error::Internal)?;
    w.finish().map_err(|_| Error::Internal)?;
    if sealed.len() as u64 > WAKE_TOKEN_MAX {
        return Err(Error::TooLarge);
    }
    Ok(WakeToken {
        key_id: key.key_id,
        expires: body.expires,
        sealed,
        ext: Ext::default(),
    })
}

/// A private `hf-push` key and its id, held by `hf-push`.
pub struct PushSecret {
    key_id: u64,
    identity: age::x25519::Identity,
}

impl PushSecret {
    /// A new random key with id `key_id`.
    #[must_use]
    pub fn generate(key_id: u64) -> Self {
        PushSecret {
            key_id,
            identity: age::x25519::Identity::generate(),
        }
    }

    /// The key from its `AGE-SECRET-KEY-1...` string.
    ///
    /// # Errors
    /// `BadRequest` when the string is not an age X25519 identity.
    pub fn from_secret(key_id: u64, secret: &str) -> Result<Self, Error> {
        let identity = age::x25519::Identity::from_str(secret).map_err(|_| Error::BadRequest)?;
        Ok(PushSecret { key_id, identity })
    }

    /// The `AGE-SECRET-KEY-1...` string, to store.
    #[must_use]
    pub fn to_secret(&self) -> Zeroizing<String> {
        use age::secrecy::ExposeSecret;
        Zeroizing::new(self.identity.to_string().expose_secret().to_owned())
    }

    /// The `age1...` recipient published in the key list.
    #[must_use]
    pub fn recipient(&self) -> String {
        self.identity.to_public().to_string()
    }

    /// The key id.
    #[must_use]
    pub fn key_id(&self) -> u64 {
        self.key_id
    }
}

impl core::fmt::Debug for PushSecret {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "PushSecret({}, ..)", self.key_id)
    }
}

fn open_sealed(identity: &age::x25519::Identity, sealed: &[u8]) -> Option<Vec<u8>> {
    let decryptor = age::Decryptor::new(sealed).ok()?;
    let reader = decryptor
        .decrypt(iter::once(identity as &dyn age::Identity))
        .ok()?;
    let mut plaintext = Vec::new();
    reader
        .take(WAKE_TOKEN_MAX + 1)
        .read_to_end(&mut plaintext)
        .ok()?;
    (plaintext.len() as u64 <= WAKE_TOKEN_MAX).then_some(plaintext)
}

/// `hf-push`'s opening of the wake token of `request` (§11.3 rule 1): the token must open with the secret
/// of its key id and hold a `wake-body` (else [`PushOutcome::Undecryptable`]), then the checks of
/// [`WakeBody::open`] against the request's mailbox and `now`, in their order.
///
/// # Errors
/// The outcome of the first check that fails.
pub fn open_wake_token(
    request: &PushRequest,
    secrets: &[PushSecret],
    now: u64,
) -> Result<WakeBody, PushOutcome> {
    let token = &request.token;
    let plaintext = secrets
        .iter()
        .find(|s| s.key_id == token.key_id)
        .and_then(|s| open_sealed(&s.identity, &token.sealed))
        .ok_or(PushOutcome::Undecryptable)?;
    WakeBody::open(&plaintext, request.mailbox.as_ref(), now)
}
