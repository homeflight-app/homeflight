//! Request paths of the relay API (wire.md §8, §9.3, §10.2): `{mailbox}`, `{transfer}` and device ids as
//! 32 lowercase hex digits, `{n}` in decimal without leading zeros.

use super::{from_decimal, from_hex, hex};
use crate::Error;
use crate::common::Id16;
use crate::limits::{CHUNKS_PER_TRANSFER, RELAY_PATH_MAX};
use crate::pairing::from_base64url;

/// One route of the relay. The method is not part of it: `/v1/mailbox/{m}/{t}/{n}` is both the `PUT`
/// and the `GET` of an object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// `/v1/capabilities` (§8.13).
    Capabilities,
    /// `/v1/live` (§8.4).
    Live,
    /// `/v1/pipe/{mailbox}/{transfer}/{n}` (§8.6).
    Pipe(Id16, Id16, u64),
    /// `/v1/watch/{mailbox}` (§8.7).
    Watch(Id16),
    /// `/v1/wake/{mailbox}` (§8.8).
    Wake(Id16),
    /// `/v1/wake-token/{mailbox}?for={device}` (§8.9).
    WakeTokenQuery(Id16, Id16),
    /// `/v1/card/{mailbox}?for={device}` (§8.9).
    CardQuery(Id16, Id16),
    /// `/v1/mailbox/{mailbox}/tokens` (§8.10).
    MailboxTokens(Id16),
    /// `/v1/mailbox/{mailbox}` (§8.10).
    MailboxList(Id16),
    /// `/v1/mailbox/{mailbox}/{transfer}` (§8.10).
    MailboxTransfer(Id16, Id16),
    /// `/v1/mailbox/{mailbox}/{transfer}/{n}` (§8.10).
    MailboxObject(Id16, Id16, u64),
    /// `/v1/presence/{mailbox}` (§8.11).
    Presence(Id16),
    /// `/v1/pair/{nameplate}`: 3 digits of a code or the 22 base64url characters of an invite (§9.3).
    Pair(String),
    /// `/v1/pair/code`: allocate a code nameplate (§9.3 rule 1).
    PairCode,
    /// `/v1/pair/{nameplate}/watch`: the pair watch of an invite's nameplate (§9.2 rule 6).
    PairWatch(String),
}

fn nameplate(s: &str) -> Result<String, Error> {
    let code = s.len() == 3 && s.bytes().all(|c| c.is_ascii_digit());
    if code || (s.len() == 22 && from_base64url(s).is_ok()) {
        Ok(s.to_owned())
    } else {
        Err(Error::BadRequest)
    }
}

fn device_query(query: Option<&str>) -> Result<Id16, Error> {
    from_hex(
        query
            .and_then(|q| q.strip_prefix("for="))
            .ok_or(Error::BadRequest)?,
    )
}

/// The number of an object: 0 the head, then the chunks (§6.1).
fn object(text: &str) -> Result<u64, Error> {
    let n = from_decimal(text)?;
    (n <= CHUNKS_PER_TRANSFER)
        .then_some(n)
        .ok_or(Error::BadRequest)
}

impl Route {
    /// Parses a request target, path and query.
    ///
    /// # Errors
    /// `BadRequest` for a target longer than 256 bytes, any other path, a query where none belongs, or an
    /// id, index or nameplate not in its single accepted form. A relay answers it `404`.
    pub fn parse(target: &str) -> Result<Self, Error> {
        if target.len() as u64 > RELAY_PATH_MAX {
            return Err(Error::BadRequest);
        }
        let (path, query) = match target.split_once('?') {
            Some((p, q)) => (p, Some(q)),
            None => (target, None),
        };
        let rest = path.strip_prefix("/v1/").ok_or(Error::BadRequest)?;
        let parts: Vec<&str> = rest.split('/').collect();
        let route = match parts.as_slice() {
            ["wake-token", m] => {
                return Ok(Route::WakeTokenQuery(from_hex(m)?, device_query(query)?));
            }
            ["card", m] => return Ok(Route::CardQuery(from_hex(m)?, device_query(query)?)),
            _ if query.is_some() => return Err(Error::BadRequest),
            ["capabilities"] => Route::Capabilities,
            ["live"] => Route::Live,
            ["pipe", m, t, n] => Route::Pipe(from_hex(m)?, from_hex(t)?, object(n)?),
            ["watch", m] => Route::Watch(from_hex(m)?),
            ["wake", m] => Route::Wake(from_hex(m)?),
            ["mailbox", m] => Route::MailboxList(from_hex(m)?),
            ["mailbox", m, "tokens"] => Route::MailboxTokens(from_hex(m)?),
            ["mailbox", m, t] => Route::MailboxTransfer(from_hex(m)?, from_hex(t)?),
            ["mailbox", m, t, n] => Route::MailboxObject(from_hex(m)?, from_hex(t)?, object(n)?),
            ["presence", m] => Route::Presence(from_hex(m)?),
            ["pair", "code"] => Route::PairCode,
            ["pair", p, "watch"] if p.len() == 22 && from_base64url(p).is_ok() => {
                Route::PairWatch(p.to_string())
            }
            ["pair", p] => Route::Pair(nameplate(p)?),
            _ => return Err(Error::BadRequest),
        };
        Ok(route)
    }

    /// The request target, path and query.
    #[must_use]
    pub fn target(&self) -> String {
        match self {
            Route::Capabilities => "/v1/capabilities".into(),
            Route::Live => "/v1/live".into(),
            Route::Pipe(m, t, n) => format!("/v1/pipe/{}/{}/{n}", hex(m), hex(t)),
            Route::Watch(m) => format!("/v1/watch/{}", hex(m)),
            Route::Wake(m) => format!("/v1/wake/{}", hex(m)),
            Route::WakeTokenQuery(m, d) => format!("/v1/wake-token/{}?for={}", hex(m), hex(d)),
            Route::CardQuery(m, d) => format!("/v1/card/{}?for={}", hex(m), hex(d)),
            Route::MailboxTokens(m) => format!("/v1/mailbox/{}/tokens", hex(m)),
            Route::MailboxList(m) => format!("/v1/mailbox/{}", hex(m)),
            Route::MailboxTransfer(m, t) => format!("/v1/mailbox/{}/{}", hex(m), hex(t)),
            Route::MailboxObject(m, t, n) => format!("/v1/mailbox/{}/{}/{n}", hex(m), hex(t)),
            Route::Presence(m) => format!("/v1/presence/{}", hex(m)),
            Route::Pair(p) => format!("/v1/pair/{p}"),
            Route::PairCode => "/v1/pair/code".into(),
            Route::PairWatch(p) => format!("/v1/pair/{p}/watch"),
        }
    }
}
