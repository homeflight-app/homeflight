//! Push (wire.md §11): the wake token a receiver gives a sender, the wake body sealed inside it, the
//! `hf-push` key list and the internal `hf-push` API.
//!
//! Byte layouts and the checks of §11.3 rule 1 that need only the opened body and the time. Sealing and
//! opening the age object and verifying the key list's signature are done by `hf-crypto`; rate limits and
//! the providers by `hf-push`.

mod api;

pub use api::{
    PUSH_KEYS_DOMAIN, PushKey, PushKeys, PushOutcome, PushRequest, PushResult, SignedPushKeys,
};

use crate::Error;
use crate::cbor::{Reader, write_text};
use crate::common::{Ext, Id16, MapWriter, Message, codec, read_map, require};
use crate::limits::{
    CLOCK_SKEW_REQUEST, PUSH_TOKEN_MAX, PUSH_TOPIC_MAX, RELATION_WAKE_TOKEN_LIFE,
    SELF_WAKE_TOKEN_LIFE, WAKE_TOKEN_MAX,
};
use crate::pairing::{enumerated, read_bool, write_bool};

/// `wake-token = {1: key id, 2: expires, 3: sealed wake body}` (§11.2 rule 3).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WakeToken {
    /// Key 1: id of the `hf-push` key the body is sealed to.
    pub key_id: u64,
    /// Key 2: expires, a copy for the sender's `plan()`.
    pub expires: u64,
    /// Key 3: the `wake-body` sealed as an age object.
    pub sealed: Vec<u8>,
    /// `crit` and unknown keys.
    pub ext: Ext,
}

impl Message for WakeToken {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let (mut m, mut seen, mut ext) = (WakeToken::default(), 0u64, Ext::default());
        read_map(r, Some(&[1, 2, 3]), &mut ext, |key, r| {
            match key {
                1 => m.key_id = r.uint()?,
                2 => m.expires = r.time()?,
                3 => m.sealed = r.bytes(1, WAKE_TOKEN_MAX)?.to_vec(),
                _ => return Ok(false),
            }
            seen |= 1 << key;
            Ok(true)
        })?;
        m.ext = ext;
        require(seen, 0b1110)?;
        Ok(m)
    }

    fn write(&self, out: &mut Vec<u8>) {
        MapWriter::default()
            .uint(1, self.key_id)
            .uint(2, self.expires)
            .bytes(3, &self.sealed)
            .finish(&self.ext, out);
    }
}

codec!(WakeToken, WAKE_TOKEN_MAX);

/// Reads a wake token embedded in another message: at most [`WAKE_TOKEN_MAX`] bytes encoded, checked
/// before it is decoded (§13).
///
/// # Errors
/// As [`Message::read`], and `BadRequest` for a longer token.
pub fn read_wake_token(r: &mut Reader<'_>) -> Result<WakeToken, Error> {
    r.bounded(WAKE_TOKEN_MAX, WakeToken::read)
}

/// Who a wake token is for (§11.2 rule 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WakeScope {
    /// Keys 5 and 7: a relation token.
    Relation {
        /// Key 5: the mailbox it wakes.
        mailbox: Id16,
        /// Key 7: the relation it was given for.
        relation: Id16,
    },
    /// Key 9 (`true`): a self token, given only to the relay in a watch or pair watch.
    SelfToken,
}

/// `wake-body`: the plaintext sealed in a wake token (§11.2 rule 1). Decoding fails unless it has keys 5
/// and 7 and no key 9, or key 9 (`true`) and neither 5 nor 7.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WakeBody {
    /// Key 1: 1 APNs, 2 FCM.
    pub service: u64,
    /// Key 2: APNs device token (hex) or FCM registration token, 1 to 512 bytes.
    pub push_token: String,
    /// Key 3: APNs topic or FCM project id, 1 to 255 bytes.
    pub topic: String,
    /// Key 4: 1 production, 2 sandbox.
    pub environment: u64,
    /// Key 6: expires.
    pub expires: u64,
    /// Key 8: minted.
    pub minted: u64,
    /// Keys 5, 7 and 9.
    pub scope: WakeScope,
    /// `crit` and unknown keys.
    pub ext: Ext,
}

#[derive(Default)]
struct BodyFields {
    service: u64,
    push_token: String,
    topic: String,
    environment: u64,
    mailbox: Option<Id16>,
    expires: u64,
    relation: Option<Id16>,
    minted: u64,
    is_self: bool,
}

impl BodyFields {
    fn read_field(&mut self, key: u64, r: &mut Reader<'_>) -> Result<bool, Error> {
        match key {
            1 => self.service = enumerated(r, 1..=2)?,
            2 => r.text(1, PUSH_TOKEN_MAX)?.clone_into(&mut self.push_token),
            3 => r.text(1, PUSH_TOPIC_MAX)?.clone_into(&mut self.topic),
            4 => self.environment = enumerated(r, 1..=2)?,
            5 => self.mailbox = Some(r.fixed()?),
            6 => self.expires = r.time()?,
            7 => self.relation = Some(r.fixed()?),
            8 => self.minted = r.time()?,
            // `9 => true`: `false` is not a value of the schema.
            9 if read_bool(r)? => self.is_self = true,
            9 => return Err(Error::BadRequest),
            _ => return Ok(false),
        }
        Ok(true)
    }
}

impl Message for WakeBody {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let (mut f, mut seen, mut ext) = (BodyFields::default(), 0u64, Ext::default());
        read_map(r, Some(&[1, 2, 3, 4, 5, 6, 7, 8, 9]), &mut ext, |key, r| {
            let known = f.read_field(key, r)?;
            if known {
                seen |= 1 << key;
            }
            Ok(known)
        })?;
        require(seen, 0b1_0101_1110)?;
        let scope = match (f.mailbox, f.relation, f.is_self) {
            (Some(mailbox), Some(relation), false) => WakeScope::Relation { mailbox, relation },
            (None, None, true) => WakeScope::SelfToken,
            _ => return Err(Error::BadRequest),
        };
        Ok(WakeBody {
            service: f.service,
            push_token: f.push_token,
            topic: f.topic,
            environment: f.environment,
            expires: f.expires,
            minted: f.minted,
            scope,
            ext,
        })
    }

    fn write(&self, out: &mut Vec<u8>) {
        let mut w = MapWriter::default();
        w.uint(1, self.service)
            .field(2, |o| write_text(o, &self.push_token))
            .field(3, |o| write_text(o, &self.topic))
            .uint(4, self.environment)
            .uint(6, self.expires)
            .uint(8, self.minted);
        match &self.scope {
            WakeScope::Relation { mailbox, relation } => {
                w.bytes(5, mailbox).bytes(7, relation);
            }
            WakeScope::SelfToken => {
                w.field(9, |o| write_bool(o, true));
            }
        }
        w.finish(&self.ext, out);
    }
}

codec!(WakeBody, WAKE_TOKEN_MAX);

impl WakeBody {
    /// The checks `hf-push` makes on an opened wake body (§11.3 rule 1), in their order: the body must
    /// decode (else [`PushOutcome::Undecryptable`]); the request's mailbox, `minted` and the token's
    /// lifetime must fit its scope (else [`PushOutcome::WrongUse`]); then it must not have expired
    /// ([`PushOutcome::Expired`]). `request_mailbox` is key 3 of the `push-request`.
    ///
    /// # Errors
    /// The outcome of the first check that fails.
    pub fn open(
        plaintext: &[u8],
        request_mailbox: Option<&Id16>,
        now: u64,
    ) -> Result<Self, PushOutcome> {
        let body = Self::decode(plaintext).map_err(|_| PushOutcome::Undecryptable)?;
        let life = match (&body.scope, request_mailbox) {
            (WakeScope::Relation { mailbox, .. }, Some(m)) if mailbox == m => {
                RELATION_WAKE_TOKEN_LIFE
            }
            (WakeScope::SelfToken, None) => SELF_WAKE_TOKEN_LIFE,
            _ => return Err(PushOutcome::WrongUse),
        };
        let last = body.minted.checked_add(life);
        if body.minted > now.saturating_add(CLOCK_SKEW_REQUEST)
            || last.is_none_or(|l| body.expires > l)
        {
            return Err(PushOutcome::WrongUse);
        }
        if body.expires <= now {
            return Err(PushOutcome::Expired);
        }
        Ok(body)
    }
}
