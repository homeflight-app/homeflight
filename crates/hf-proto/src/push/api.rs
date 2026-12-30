//! The `hf-push` key list (wire.md §11.1) and the internal `hf-push` API (§11.3).

use super::{WakeToken, read_wake_token};
use crate::Error;
use crate::cbor::{Reader, write_array_head, write_text};
use crate::common::{
    Ext, Id16, MapWriter, Message, Signable, Signed, Verified, codec, read_map, require,
};
use crate::limits::{
    AGE_RECIPIENT_MAX, PUSH_KEY_MAX_LIFE, PUSH_KEYS_MAX, PUSH_NOTICE_MAX, PUSH_REQUEST_MAX,
};

/// Domain of the signed push-key list.
pub const PUSH_KEYS_DOMAIN: &str = "homeflight/v1/push-keys";

/// `push-key = {1: key id, 2: age X25519 recipient, 3: not after}`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PushKey {
    /// Key 1: key id.
    pub key_id: u64,
    /// Key 2: the age X25519 recipient (`age1...`), 1 to 4096 bytes.
    pub recipient: String,
    /// Key 3: not after.
    pub not_after: u64,
    /// Unknown keys.
    pub ext: Ext,
}

impl Message for PushKey {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let (mut m, mut seen) = (PushKey::default(), 0u64);
        read_map(r, None, &mut m.ext, |key, r| {
            match key {
                1 => m.key_id = r.uint()?,
                2 => r.text(1, AGE_RECIPIENT_MAX)?.clone_into(&mut m.recipient),
                3 => m.not_after = r.time()?,
                _ => return Ok(false),
            }
            seen |= 1 << key;
            Ok(true)
        })?;
        require(seen, 0b1110)?;
        Ok(m)
    }

    fn write(&self, out: &mut Vec<u8>) {
        MapWriter::default()
            .uint(1, self.key_id)
            .field(2, |o| write_text(o, &self.recipient))
            .uint(3, self.not_after)
            .finish(&self.ext, out);
    }
}

/// `push-keys = {1: [1..2 push-key], 2: issued}`, signed by the push-key signing key (§11.1).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PushKeys {
    /// Key 1: one or two keys.
    pub keys: Vec<PushKey>,
    /// Key 2: issued.
    pub issued: u64,
    /// `crit` and unknown keys.
    pub ext: Ext,
}

impl Message for PushKeys {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let (mut m, mut seen, mut ext) = (PushKeys::default(), 0u64, Ext::default());
        read_map(r, Some(&[1, 2]), &mut ext, |key, r| {
            match key {
                1 => m.keys = r.array(1, 2, 1, PushKey::read)?,
                2 => m.issued = r.time()?,
                _ => return Ok(false),
            }
            seen |= 1 << key;
            Ok(true)
        })?;
        m.ext = ext;
        require(seen, 0b110)?;
        Ok(m)
    }

    fn write(&self, out: &mut Vec<u8>) {
        MapWriter::default()
            .field(1, |o| {
                write_array_head(o, self.keys.len());
                self.keys.iter().for_each(|k| k.write(o));
            })
            .uint(2, self.issued)
            .finish(&self.ext, out);
    }
}

impl Signable for PushKeys {
    const DOMAIN: &'static str = PUSH_KEYS_DOMAIN;
    const MAX_SIGNED: u64 = PUSH_KEYS_MAX;
}

codec!(PushKeys, PUSH_KEYS_MAX);

impl PushKeys {
    /// The checks of §11.1 besides the signature: `issued` is not older than `newest_issued`, the newest
    /// `issued` the device has accepted (0 for none), and no `not after` is more than 400 days after
    /// `issued`.
    ///
    /// # Errors
    /// `Rejected` when either fails.
    pub fn check(keys: &Verified<Self>, newest_issued: u64) -> Result<(), Error> {
        let last = keys.issued.checked_add(PUSH_KEY_MAX_LIFE);
        let ok = keys.issued >= newest_issued
            && keys
                .keys
                .iter()
                .all(|k| last.is_some_and(|l| k.not_after <= l));
        if ok { Ok(()) } else { Err(Error::Rejected) }
    }
}

/// `signed-push-keys = signed<push-keys>`, published in `/v1/capabilities`.
pub type SignedPushKeys = Signed<PushKeys>;

/// `push-request = {1: wake token, 2: notice, 3: mailbox id}`: `hf-relay` to `hf-push`, `POST /push`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PushRequest {
    /// Key 1: the wake token.
    pub token: WakeToken,
    /// Key 2: opaque notice, 1 to 2700 bytes, forwarded as is.
    pub notice: Option<Vec<u8>>,
    /// Key 3: the path mailbox of a wake; absent when a watch or pair watch fires.
    pub mailbox: Option<Id16>,
    /// Unknown keys.
    pub ext: Ext,
}

impl Message for PushRequest {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let (mut m, mut seen) = (PushRequest::default(), 0u64);
        read_map(r, None, &mut m.ext, |key, r| {
            match key {
                1 => m.token = read_wake_token(r)?,
                2 => m.notice = Some(r.bytes(1, PUSH_NOTICE_MAX)?.to_vec()),
                3 => m.mailbox = Some(r.fixed()?),
                _ => return Ok(false),
            }
            seen |= 1 << key;
            Ok(true)
        })?;
        require(seen, 0b10)?;
        Ok(m)
    }

    fn write(&self, out: &mut Vec<u8>) {
        let mut w = MapWriter::default();
        w.field(1, |o| self.token.write(o));
        if let Some(n) = &self.notice {
            w.bytes(2, n);
        }
        if let Some(m) = &self.mailbox {
            w.bytes(3, m);
        }
        w.finish(&self.ext, out);
    }
}

codec!(PushRequest, PUSH_REQUEST_MAX);

/// The outcome of a push (§11.3).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PushOutcome {
    /// 1.
    #[default]
    Sent,
    /// 2: the token's `expires` has passed.
    Expired,
    /// 3.
    RateLimited,
    /// 4: the token does not open, or its plaintext is not a `wake-body`.
    Undecryptable,
    /// 5.
    ProviderError,
    /// 6: the token does not fit the request or its lifetime is too long.
    WrongUse,
}

const OUTCOMES: [PushOutcome; 6] = [
    PushOutcome::Sent,
    PushOutcome::Expired,
    PushOutcome::RateLimited,
    PushOutcome::Undecryptable,
    PushOutcome::ProviderError,
    PushOutcome::WrongUse,
];

impl PushOutcome {
    /// The number sent on the wire.
    #[must_use]
    pub fn code(self) -> u64 {
        match self {
            PushOutcome::Sent => 1,
            PushOutcome::Expired => 2,
            PushOutcome::RateLimited => 3,
            PushOutcome::Undecryptable => 4,
            PushOutcome::ProviderError => 5,
            PushOutcome::WrongUse => 6,
        }
    }

    /// The outcome with this number, if it is defined.
    #[must_use]
    pub fn from_code(code: u64) -> Option<Self> {
        OUTCOMES.into_iter().find(|o| o.code() == code)
    }
}

/// `push-result = {1: outcome}`: the answer of `POST /push`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PushResult {
    /// Key 1.
    pub outcome: PushOutcome,
    /// Unknown keys.
    pub ext: Ext,
}

impl Message for PushResult {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let (mut m, mut seen) = (PushResult::default(), false);
        read_map(r, None, &mut m.ext, |key, r| {
            if key != 1 {
                return Ok(false);
            }
            m.outcome = PushOutcome::from_code(r.uint()?).ok_or(Error::BadRequest)?;
            seen = true;
            Ok(true)
        })?;
        if seen { Ok(m) } else { Err(Error::BadRequest) }
    }

    fn write(&self, out: &mut Vec<u8>) {
        MapWriter::default()
            .uint(1, self.outcome.code())
            .finish(&self.ext, out);
    }
}

codec!(PushResult, PUSH_REQUEST_MAX);
