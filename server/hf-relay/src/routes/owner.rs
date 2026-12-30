//! Owner requests (§8.3): the check every mailbox-owner endpoint runs before it reads its body.

use axum::http::{HeaderMap, Uri};
use hf_crypto::{kdf, verify};
use hf_proto::Error;
use hf_proto::common::Id16;
use hf_proto::relay::OwnerAuth;

use crate::error::ApiError;
use crate::state::State;

/// Longest request target (§13).
const TARGET_MAX: usize = 256;

fn header<'a>(headers: &'a HeaderMap, name: &str) -> Result<&'a str, Error> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .ok_or(Error::BadRequest)
}

/// Checks the `HF-Key`, `HF-Time` and `HF-Sig` of a request for `mailbox` against `method`, the request
/// target of `uri` as sent and `body`.
///
/// # Errors
/// `BadRequest` for malformed headers or a target over 256 bytes, `AuthFailed`
/// (carrying the relay time) for a skewed clock, a bad signature or a key that is not the mailbox's, `NotFound` for a signed request to a mailbox that
/// is not registered, and
/// `RateLimited` over the owner-request limit, which only a verified request counts against.
pub fn authenticate(
    state: &State,
    method: &str,
    uri: &Uri,
    headers: &HeaderMap,
    body: &[u8],
    mailbox: &Id16,
) -> Result<(), ApiError> {
    let body_hash = kdf::hash(body);
    signed(state, headers, uri, mailbox, |auth, target, origin, now| {
        verify::owner_request(auth, method, target, origin, &body_hash, mailbox, now)
    })
}

/// [`authenticate`] for a pipe `GET`, the only request whose signature may be old (§8.3).
///
/// # Errors
/// As [`authenticate`].
pub fn authenticate_pipe_get(
    state: &State,
    uri: &Uri,
    headers: &HeaderMap,
    mailbox: &Id16,
) -> Result<(), ApiError> {
    signed(state, headers, uri, mailbox, |auth, target, origin, now| {
        verify::pipe_get_request(auth, target, origin, mailbox, now)
    })
}

fn signed(
    state: &State,
    headers: &HeaderMap,
    uri: &Uri,
    mailbox: &Id16,
    check: impl FnOnce(&OwnerAuth, &str, &str, u64) -> Result<(), Error>,
) -> Result<(), ApiError> {
    let auth = OwnerAuth::parse(
        header(headers, "hf-key")?,
        header(headers, "hf-time")?,
        header(headers, "hf-sig")?,
    )?;
    let now = state.clock.now();
    let target = uri
        .path_and_query()
        .map_or_else(|| uri.path(), |p| p.as_str());
    if target.len() > TARGET_MAX {
        return Err(Error::BadRequest.into());
    }
    check(&auth, target, &state.config.origin, now).map_err(|code| ApiError {
        code,
        retry_after: None,
        time: Some(now),
    })?;
    // Only after the signature: whether a mailbox exists is for its owner to learn.
    if !state.is_registered(mailbox) {
        return Err(Error::NotFound.into());
    }
    // Charged only now: an unsigned request costs the sender its IP allowance, never the owner's.
    state.limits.check_owner(*mailbox)?;
    Ok(())
}
