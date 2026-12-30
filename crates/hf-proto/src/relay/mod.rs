//! Relay API (wire.md §8, `relay.cddl`): the bodies, the header values, the request paths and the frames of
//! the live connection that `hf-relay` and its clients exchange.
//!
//! Sans-IO: typed values with `decode`/`encode`, header values with `parse`/`format` functions and the exact
//! bytes the signatures cover. Ed25519, BLAKE3, `derive_key` and Argon2id run in `hf-crypto`; relay state,
//! clocks beyond a given `now` and HTTP are outside this crate. Wake tokens and push keys are the types of
//! `push`.

mod bodies;
mod headers;
mod live;
mod messages;
mod paths;
mod registration;

pub use bodies::{
    Capabilities, Limits, MailboxItem, MailboxList, WakeRequest, WatchCreated, WatchRequest,
};
pub use headers::{
    BytePath, OwnerAuth, QuotaStatusHeader, RELAY_REQUEST_DOMAIN, format_hash_header, metrics,
    owner_request_input, owner_request_tbs, parse_hash_header,
};
pub use live::{
    LIVE_HELLO_DOMAIN, LiveToClient, LiveToRelay, is_unknown_live_frame, live_hello_input,
    live_hello_tbs, node_proof_input,
};
pub use messages::{
    LiveChallenge, LiveHello, LiveWelcome, PipeOffer, QueryKind, QueryReply, RelayQuery,
    TokenUpdate,
};
pub use paths::Route;
pub use registration::{
    POW_ASSOCIATED_DATA, PowParams, PowSolution, Registration, leading_zero_bits, pow_password,
};

use crate::Error;
use crate::cbor::Reader;
use crate::common::{Ext, MapWriter, Message, codec, read_map, require};
use crate::limits::RELAY_SMALL_MAX;

/// `derive_key` context of the mailbox id (§8.1 rule 2).
pub const MAILBOX_ID_CONTEXT: &str = "homeflight 2026-12-13 mailbox id";
/// `derive_key` context of the relay token a sender shows in `HF-Token` (§8.2 rule 2).
pub const RELAY_TOKEN_CONTEXT: &str = "homeflight 2026-12-13 relay token";
/// `derive_key` context of the token hash a receiver registers (§8.2 rule 2).
pub const TOKEN_HASH_CONTEXT: &str = "homeflight 2026-12-13 send token hash";
/// WebSocket subprotocol of `/v1/live` (§8.4).
pub const LIVE_SUBPROTOCOL: &str = "homeflight.v1";

/// The bucket a quota is paid from: `1` free.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum QuotaTier {
    /// The free daily quota.
    #[default]
    Free,
}

impl QuotaTier {
    /// The wire value.
    #[must_use]
    pub fn code(self) -> u64 {
        match self {
            QuotaTier::Free => 1,
        }
    }

    /// The tier of a wire value.
    ///
    /// # Errors
    /// `BadRequest` for any value but 1.
    pub fn from_code(code: u64) -> Result<Self, Error> {
        match code {
            1 => Ok(QuotaTier::Free),
            _ => Err(Error::BadRequest),
        }
    }
}

/// `quota-status = {1: tier, 2: used today, 3: daily limit, 4: resets at}` (§8.4 type 11).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QuotaStatus {
    /// Key 1: the bucket.
    pub tier: QuotaTier,
    /// Key 2: bytes used today.
    pub used: u64,
    /// Key 3: daily limit, bytes.
    pub limit: u64,
    /// Key 4: when the day resets.
    pub resets: u64,
    /// Unknown keys.
    pub ext: Ext,
}

impl Message for QuotaStatus {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let (mut m, mut seen) = (QuotaStatus::default(), 0u64);
        read_map(r, None, &mut m.ext, |key, r| {
            match key {
                1 => m.tier = QuotaTier::from_code(r.uint()?)?,
                2 => m.used = r.uint()?,
                3 => m.limit = r.uint()?,
                4 => m.resets = r.time()?,
                _ => return Ok(false),
            }
            seen |= 1 << key;
            Ok(true)
        })?;
        require(seen, 0b1_1110)?;
        Ok(m)
    }

    fn write(&self, out: &mut Vec<u8>) {
        MapWriter::default()
            .uint(1, self.tier.code())
            .uint(2, self.used)
            .uint(3, self.limit)
            .uint(4, self.resets)
            .finish(&self.ext, out);
    }
}

codec!(QuotaStatus, RELAY_SMALL_MAX);

/// `relay-error = {1: code, 2: retry after seconds, 3: relay time}` (§12): the body of every error answer
/// and the `error` frame of the live connection. A code outside §12 is kept as received ([`Error::Unknown`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayError {
    /// Key 1: the error.
    pub code: Error,
    /// Key 2: seconds to wait before retrying.
    pub retry_after: Option<u64>,
    /// Key 3: the relay's time, with `auth-failed` (§8.3).
    pub time: Option<u64>,
    /// Unknown keys.
    pub ext: Ext,
}

impl Message for RelayError {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let (mut code, mut retry_after, mut time, mut ext) = (None, None, None, Ext::default());
        read_map(r, None, &mut ext, |key, r| {
            match key {
                1 => {
                    let n = r.uint()?;
                    code = Some(Error::from_code(n).unwrap_or(Error::Unknown(n)));
                }
                2 => retry_after = Some(r.uint()?),
                3 => time = Some(r.time()?),
                _ => return Ok(false),
            }
            Ok(true)
        })?;
        Ok(RelayError {
            code: code.ok_or(Error::BadRequest)?,
            retry_after,
            time,
            ext,
        })
    }

    fn write(&self, out: &mut Vec<u8>) {
        let mut w = MapWriter::default();
        w.uint(1, self.code.code());
        if let Some(s) = self.retry_after {
            w.uint(2, s);
        }
        if let Some(t) = self.time {
            w.uint(3, t);
        }
        w.finish(&self.ext, out);
    }
}

codec!(RelayError, RELAY_SMALL_MAX);

/// Lowercase hex, as in paths.
#[must_use]
pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    bytes
        .iter()
        .flat_map(|b| [DIGITS[usize::from(b >> 4)], DIGITS[usize::from(b & 15)]])
        .map(char::from)
        .collect()
}

/// Decodes exactly `2 * N` lowercase hex digits (the only form [`hex`] writes).
///
/// # Errors
/// `BadRequest` on any other length or character.
pub fn from_hex<const N: usize>(s: &str) -> Result<[u8; N], Error> {
    let digit = |c: u8| match c {
        b'0'..=b'9' => Ok(c - b'0'),
        b'a'..=b'f' => Ok(c - b'a' + 10),
        _ => Err(Error::BadRequest),
    };
    if s.len() != 2 * N {
        return Err(Error::BadRequest);
    }
    let mut out = [0u8; N];
    for (o, pair) in out.iter_mut().zip(s.as_bytes().chunks(2)) {
        *o = digit(pair[0])? << 4 | digit(pair[1])?;
    }
    Ok(out)
}

/// A decimal number without sign or leading zeros (only `0` itself starts with `0`).
///
/// # Errors
/// `BadRequest` on any other text or a value above `u64::MAX`.
pub fn from_decimal(s: &str) -> Result<u64, Error> {
    let canonical = s == "0" || (!s.is_empty() && !s.starts_with('0'));
    if !canonical || !s.bytes().all(|c| c.is_ascii_digit()) {
        return Err(Error::BadRequest);
    }
    s.parse().map_err(|_| Error::BadRequest)
}
