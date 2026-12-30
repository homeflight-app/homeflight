//! Header values and other text of the relay API: owner request signatures (§8.3), `HF-Token` and
//! `HF-Token-Hash` (§8.2, §8.6), `HF-Quota-Status` (§8.11) and the metrics text (§8.15).

use core::fmt::Write as _;

use super::{QuotaTier, from_decimal};
use crate::Error;
use crate::cbor::{write_array_head, write_bytes, write_text, write_uint};
use crate::common::{Hash32, PublicKey, Signature, signing_input};
use crate::limits::{CLOCK_SKEW_REQUEST, PIPE_GET_SIGNATURE_LIFE, TIME_LIMIT};
use crate::pairing::{base64url, from_base64url};

/// Domain of an owner request signature.
pub const RELAY_REQUEST_DOMAIN: &str = "homeflight/v1/relay-request";

fn parse_b64<const N: usize>(value: &str) -> Result<[u8; N], Error> {
    if value.len() != (N * 4).div_ceil(3) {
        return Err(Error::BadRequest);
    }
    from_base64url(value)?
        .try_into()
        .map_err(|_| Error::BadRequest)
}

/// base64url of a 32-byte value: `HF-Token` (the relay token) and `HF-Token-Hash`.
#[must_use]
pub fn format_hash_header(value: &Hash32) -> String {
    base64url(value)
}

/// Parses an `HF-Token` or `HF-Token-Hash` value: exactly 43 base64url characters. A relay answers a
/// malformed `HF-Token` like an invalid one (§8.2 rule 4).
///
/// # Errors
/// `BadRequest` on any other value.
pub fn parse_hash_header(value: &str) -> Result<Hash32, Error> {
    parse_b64(value)
}

/// `owner-request-tbs = [method, path, origin, time, BLAKE3(body)]`, encoded (§8.3). `path` is the request
/// target exactly as sent; `body_hash` is BLAKE3 of the body, of the empty string when there is none.
#[must_use]
pub fn owner_request_tbs(
    method: &str,
    path: &str,
    origin: &str,
    time: u64,
    body_hash: &Hash32,
) -> Vec<u8> {
    let mut out = Vec::new();
    write_array_head(&mut out, 5);
    write_text(&mut out, method);
    write_text(&mut out, path);
    write_text(&mut out, origin);
    write_uint(&mut out, time);
    write_bytes(&mut out, body_hash);
    out
}

/// `homeflight/v1/relay-request || 0x00 || tbs`: what the mailbox key signs (`HF-Sig`).
#[must_use]
pub fn owner_request_input(tbs: &[u8]) -> Vec<u8> {
    signing_input(RELAY_REQUEST_DOMAIN, tbs)
}

/// The three headers of an owner request (§8.3): `HF-Key`, `HF-Time` and `HF-Sig`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerAuth {
    /// `HF-Key`: the mailbox key.
    pub key: PublicKey,
    /// `HF-Time`: the time the request was signed.
    pub time: u64,
    /// `HF-Sig`: the signature over [`owner_request_input`].
    pub sig: Signature,
}

impl OwnerAuth {
    /// The header names and values, in the order `HF-Key`, `HF-Time`, `HF-Sig`.
    #[must_use]
    pub fn headers(&self) -> [(&'static str, String); 3] {
        [
            ("HF-Key", base64url(&self.key)),
            ("HF-Time", self.time.to_string()),
            ("HF-Sig", base64url(&self.sig)),
        ]
    }

    /// Parses the three header values.
    ///
    /// # Errors
    /// `BadRequest` when a value is malformed or the time is not below 2^40.
    pub fn parse(key: &str, time: &str, sig: &str) -> Result<Self, Error> {
        let time = from_decimal(time)?;
        if time >= TIME_LIMIT {
            return Err(Error::BadRequest);
        }
        Ok(OwnerAuth {
            key: parse_b64(key)?,
            time,
            sig: parse_b64(sig)?,
        })
    }

    /// Checks the time against the relay clock `now` (§8.3).
    ///
    /// # Errors
    /// `AuthFailed` when they are more than 60 seconds apart; the answer then carries the relay time.
    pub fn check_time(&self, now: u64) -> Result<(), Error> {
        if self.time.abs_diff(now) > CLOCK_SKEW_REQUEST {
            Err(Error::AuthFailed)
        } else {
            Ok(())
        }
    }

    /// [`OwnerAuth::check_time`] for the one request that may be late, a pipe `GET` (§8.3): the time
    /// may be [`PIPE_GET_SIGNATURE_LIFE`] seconds old, but no further ahead than any other.
    ///
    /// # Errors
    /// `AuthFailed` when it is older or further ahead.
    pub fn check_pipe_get_time(&self, now: u64) -> Result<(), Error> {
        if self.time < now && now - self.time <= PIPE_GET_SIGNATURE_LIFE {
            return Ok(());
        }
        self.check_time(now)
    }
}

/// `HF-Quota-Status: {tier},{bytes left today},{resets at}` of a `200` presence answer (§8.11).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuotaStatusHeader {
    /// The bucket the receiver would pay from.
    pub tier: QuotaTier,
    /// Bytes left today.
    pub left: u64,
    /// When the day resets.
    pub resets: u64,
}

impl QuotaStatusHeader {
    /// The header value.
    #[must_use]
    pub fn format(&self) -> String {
        format!("{},{},{}", self.tier.code(), self.left, self.resets)
    }

    /// Parses a header value: three decimal numbers without leading zeros, separated by commas.
    ///
    /// # Errors
    /// `BadRequest` on any other value, a tier other than 1, or a reset time not below 2^40.
    pub fn parse(value: &str) -> Result<Self, Error> {
        let mut parts = value.split(',');
        let mut next = || parts.next().ok_or(Error::BadRequest).and_then(from_decimal);
        let (tier, left, resets) = (next()?, next()?, next()?);
        if parts.next().is_some() || resets >= TIME_LIMIT {
            return Err(Error::BadRequest);
        }
        Ok(QuotaStatusHeader {
            tier: QuotaTier::from_code(tier)?,
            left,
            resets,
        })
    }
}

/// The `path` label of `hf_relay_bytes_total` (§8.15 rule 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BytePath {
    /// The relay pipe.
    Pipe,
    /// The deployment's `iroh-relay`.
    IrohRelay,
    /// Live connections and small bodies.
    Control,
    /// The server mailbox.
    Mailbox,
}

impl BytePath {
    fn label(self) -> &'static str {
        match self {
            BytePath::Pipe => "pipe",
            BytePath::IrohRelay => "iroh_relay",
            BytePath::Control => "control",
            BytePath::Mailbox => "mailbox",
        }
    }
}

/// The counters of §8.15 rule 2 in the Prometheus text format. They carry no other label.
#[must_use]
pub fn metrics(bytes: &[(BytePath, u64)], exhausted: &[(QuotaTier, u64)]) -> String {
    let mut out = String::from("# TYPE hf_relay_bytes_total counter\n");
    for (path, n) in bytes {
        _ = writeln!(out, "hf_relay_bytes_total{{path=\"{}\"}} {n}", path.label());
    }
    out.push_str("# TYPE hf_relay_quota_exhausted_total counter\n");
    for (tier, n) in exhausted {
        let tier = match tier {
            QuotaTier::Free => "free",
        };
        _ = writeln!(out, "hf_relay_quota_exhausted_total{{tier=\"{tier}\"}} {n}");
    }
    out
}
