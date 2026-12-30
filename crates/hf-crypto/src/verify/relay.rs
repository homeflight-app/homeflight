//! Relay authentication: the `hf-push` key list (§11.1), the live hello (§8.4) and owner requests (§8.3).

use crate::kdf;
use hf_proto::Error;
use hf_proto::common::{Hash32, Id16, PublicKey, Verified};
use hf_proto::push::{PushKeys, SignedPushKeys};
use hf_proto::relay::{
    LiveHello, OwnerAuth, live_hello_input, live_hello_tbs, node_proof_input, owner_request_input,
    owner_request_tbs,
};

use super::checked;
use crate::ids::mailbox_id;
use crate::sign::{verify_message, verify_signed};

/// The `hf-push` key list signed by the pinned push-key signing key, that passes `PushKeys::check`
/// against `newest_issued`, the newest `issued` the device has accepted (0 for none) (§11.1).
///
/// # Errors
/// `Rejected` when the signature or the check fails.
pub fn push_keys(
    signed: SignedPushKeys,
    pinned: &PublicKey,
    newest_issued: u64,
) -> Result<Verified<PushKeys>, Error> {
    let keys = checked(signed, |k| verify_signed(pinned, k))?;
    PushKeys::check(&keys, newest_issued)?;
    Ok(keys)
}

/// Both signatures of a live `hello` over `live-hello-tbs` built from the connection's challenge `nonce`
/// and the relay's `origin`: key 2 by the mailbox key, key 7 by the node key (§8.4 rule 2).
///
/// # Errors
/// `AuthFailed` when either fails.
pub fn live_hello(hello: &LiveHello, nonce: &[u8; 32], origin: &str) -> Result<(), Error> {
    let tbs = live_hello_tbs(nonce, origin, &hello.mailbox_key, &hello.node_id);
    let ok = verify_message(&hello.mailbox_key, &live_hello_input(&tbs), &hello.sig)
        && verify_message(&hello.node_id, &node_proof_input(&tbs), &hello.node_sig);
    if ok { Ok(()) } else { Err(Error::AuthFailed) }
}

/// An owner request (§8.3): `HF-Time` within 60 seconds of `now`, the `mailbox` of the path derived from
/// `HF-Key`, and `HF-Sig` over `[method, path, origin, time, body_hash]`, with `path` as sent (path and
/// query) and `body_hash` the BLAKE3 of the body (of the empty string when there is none).
///
/// # Errors
/// `AuthFailed` when any fails.
pub fn owner_request(
    auth: &OwnerAuth,
    method: &str,
    path: &str,
    origin: &str,
    body_hash: &Hash32,
    mailbox: &Id16,
    now: u64,
) -> Result<(), Error> {
    auth.check_time(now)?;
    signed_by_owner(auth, method, path, origin, body_hash, mailbox)
}

/// [`owner_request`] for a pipe `GET` (`path` is `/v1/pipe/{mailbox}/{transfer}/{n}`, no body), whose
/// time may be `PIPE_GET_SIGNATURE_LIFE` old (§8.3). Nothing else may be checked with it.
///
/// # Errors
/// `AuthFailed` when any check fails.
pub fn pipe_get_request(
    auth: &OwnerAuth,
    path: &str,
    origin: &str,
    mailbox: &Id16,
    now: u64,
) -> Result<(), Error> {
    auth.check_pipe_get_time(now)?;
    signed_by_owner(auth, "GET", path, origin, &kdf::hash(b""), mailbox)
}

fn signed_by_owner(
    auth: &OwnerAuth,
    method: &str,
    path: &str,
    origin: &str,
    body_hash: &Hash32,
    mailbox: &Id16,
) -> Result<(), Error> {
    let tbs = owner_request_tbs(method, path, origin, auth.time, body_hash);
    if mailbox_id(&auth.key) == *mailbox
        && verify_message(&auth.key, &owner_request_input(&tbs), &auth.sig)
    {
        Ok(())
    } else {
        Err(Error::AuthFailed)
    }
}
