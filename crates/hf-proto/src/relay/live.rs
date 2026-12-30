//! The frames of `WS /v1/live` (wire.md §8.4): `live-to-client` and `live-to-relay`, each `[type, map]`
//! in one binary WebSocket message of at most 64 KiB, and the bytes the `hello` signatures cover.

use super::messages::{
    LiveChallenge, LiveHello, LiveWelcome, PipeOffer, QueryReply, RelayQuery, TokenUpdate,
};
use super::{QuotaStatus, RelayError};
use crate::Error;
use crate::cbor::{Reader, decode_all, write_array_head, write_bytes, write_text, write_uint};
use crate::common::{Message, PublicKey, codec, signing_input};
use crate::limits::LIVE_MESSAGE_MAX;

const NODE_PROOF_DOMAIN: &str = "homeflight/v1/node-proof";

/// Domain of the mailbox key's `hello` signature (key 2).
pub const LIVE_HELLO_DOMAIN: &str = "homeflight/v1/live-hello";

/// A frame from the relay to the device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveToClient {
    /// 1: sent on upgrade.
    Challenge(LiveChallenge),
    /// 3: answer to `hello`.
    Welcome(Box<LiveWelcome>),
    /// 5: a sender is waiting on the pipe (§8.6).
    PipeOffer(PipeOffer),
    /// 6: a wake-token or card query (§8.9).
    Query(RelayQuery),
    // 10 is reserved (§8.6).
    /// 11: quota status.
    QuotaStatus(QuotaStatus),
    /// 12: an error.
    Error(RelayError),
}

/// A frame from the device to the relay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveToRelay {
    /// 2: answer to `challenge`.
    Hello(Box<LiveHello>),
    /// 4: token hashes to add and remove.
    Tokens(TokenUpdate),
    /// 7: answer to a `query`.
    QueryReply(QueryReply),
    // 9 is reserved (§8.6).
}

fn frame(out: &mut Vec<u8>, kind: u64, body: &dyn Fn(&mut Vec<u8>)) {
    write_array_head(out, 2);
    write_uint(out, kind);
    body(out);
}

impl Message for LiveToClient {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        r.array_len(2, 2)?;
        let m = match r.uint()? {
            1 => LiveToClient::Challenge(LiveChallenge::read(r)?),
            3 => LiveToClient::Welcome(Box::new(LiveWelcome::read(r)?)),
            5 => LiveToClient::PipeOffer(PipeOffer::read(r)?),
            6 => LiveToClient::Query(RelayQuery::read(r)?),
            11 => LiveToClient::QuotaStatus(QuotaStatus::read(r)?),
            12 => LiveToClient::Error(RelayError::read(r)?),
            _ => return Err(Error::BadRequest),
        };
        r.leave();
        Ok(m)
    }

    fn write(&self, out: &mut Vec<u8>) {
        match self {
            LiveToClient::Challenge(m) => frame(out, 1, &|o| m.write(o)),
            LiveToClient::Welcome(m) => frame(out, 3, &|o| m.write(o)),
            LiveToClient::PipeOffer(m) => frame(out, 5, &|o| m.write(o)),
            LiveToClient::Query(m) => frame(out, 6, &|o| m.write(o)),
            LiveToClient::QuotaStatus(m) => frame(out, 11, &|o| m.write(o)),
            LiveToClient::Error(m) => frame(out, 12, &|o| m.write(o)),
        }
    }
}

codec!(LiveToClient, LIVE_MESSAGE_MAX);

impl Message for LiveToRelay {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        r.array_len(2, 2)?;
        let m = match r.uint()? {
            2 => LiveToRelay::Hello(Box::new(LiveHello::read(r)?)),
            4 => LiveToRelay::Tokens(TokenUpdate::read(r)?),
            7 => LiveToRelay::QueryReply(QueryReply::read(r)?),
            _ => return Err(Error::BadRequest),
        };
        r.leave();
        Ok(m)
    }

    fn write(&self, out: &mut Vec<u8>) {
        match self {
            LiveToRelay::Hello(m) => frame(out, 2, &|o| m.write(o)),
            LiveToRelay::Tokens(m) => frame(out, 4, &|o| m.write(o)),
            LiveToRelay::QueryReply(m) => frame(out, 7, &|o| m.write(o)),
        }
    }
}

codec!(LiveToRelay, LIVE_MESSAGE_MAX);

/// Whether `bytes` is a frame of a type that version 1 does not send in either direction, and well formed in
/// all else (§2.1). A later version may send one: whoever gets it ignores it and keeps the connection.
#[must_use]
pub fn is_unknown_live_frame(bytes: &[u8]) -> bool {
    let kind = decode_all(bytes, LIVE_MESSAGE_MAX, |r| {
        r.array_len(2, 2)?;
        let kind = r.uint()?;
        r.skip()?;
        r.leave();
        Ok(kind)
    });
    kind.is_ok_and(|kind| !matches!(kind, 1..=7 | 11 | 12))
}

/// `live-hello-tbs = [nonce, origin, mailbox key, node]`, encoded (§8.4 rule 2).
#[must_use]
pub fn live_hello_tbs(
    nonce: &[u8; 32],
    origin: &str,
    mailbox_key: &PublicKey,
    node_id: &PublicKey,
) -> Vec<u8> {
    let mut out = Vec::new();
    write_array_head(&mut out, 4);
    write_bytes(&mut out, nonce);
    write_text(&mut out, origin);
    write_bytes(&mut out, mailbox_key);
    write_bytes(&mut out, node_id);
    out
}

/// `homeflight/v1/live-hello || 0x00 || tbs`: what the mailbox key signs (`hello` key 2).
#[must_use]
pub fn live_hello_input(tbs: &[u8]) -> Vec<u8> {
    signing_input(LIVE_HELLO_DOMAIN, tbs)
}

/// `homeflight/v1/node-proof || 0x00 || tbs`: what the iroh node key signs (`hello` key 7).
#[must_use]
pub fn node_proof_input(tbs: &[u8]) -> Vec<u8> {
    signing_input(NODE_PROOF_DOMAIN, tbs)
}
