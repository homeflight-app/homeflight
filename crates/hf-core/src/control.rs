//! The controls about a transfer (wire.md §7.2): the receiver's answers (types 1, 2, 4 and 6), what the sender
//! does with one (§4.6, last paragraph), and the sender's `cancel` (type 5). An own device's `folders`
//! (type 24) and a paired device's `card-update` (type 7) and `wake-tokens` (type 8) travel the same way.

use std::path::Path;
use std::time::Duration;

use hf_crypto::envelope::{PrekeySecret, Seal, TagKey, seal_control};
use hf_crypto::kdf::signed_hash;
use hf_proto::Error as ProtoError;
use hf_proto::common::{Hash32, Id16, PublicKey};
use hf_proto::control::{Control, Folders};
use hf_proto::envelope::manifest::KIND_CONTROL;
use hf_proto::identity::card::SignedCard;
use hf_proto::push::WakeToken;

use crate::error::Error;
use crate::guardian::persons;
use crate::peer::Peer;
use crate::permissions::{self, Places};
use crate::push::registration;
use crate::relations;
use crate::state::{self, Registration, Secret, SharedRelation, State, StoredWakeToken};

mod asked;
mod encode;
pub(crate) mod receipt;
mod unseal;

pub use asked::Asked;
use encode::encode;
pub(crate) use unseal::Signed;
use unseal::open_any;

/// How long an answer's envelope gives its addressee to take it.
const VALID: u64 = 24 * 3600;

/// Times a chunk is sent again because the receiver asked (§4.6 step 9).
const RETRIES: u8 = 3;

/// The `cancel` reason "by user".
const BY_USER: u64 = 1;

/// A control one paired device sends another: about a transfer, its folders or its card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    /// Every chunk verified and written.
    Ack {
        /// The transfer acknowledged.
        transfer: Id16,
        /// BLAKE3 of the signed manifest acknowledged.
        manifest_hash: Hash32,
    },
    /// An `ack` with what the target of a hold signed; only ever sent, as it is received as an `ack`.
    Receipt {
        /// The transfer acknowledged.
        transfer: Id16,
        /// BLAKE3 of the signed manifest acknowledged.
        manifest_hash: Hash32,
        /// The encoded `signed-manifest` of the target's `ack` to this guardian.
        signed: Vec<u8>,
    },
    /// Chunks to send again.
    Retry {
        /// The transfer.
        transfer: Id16,
        /// The chunk indexes.
        chunks: Vec<u64>,
        /// The receiver's attempt, 1 to 3.
        attempt: u64,
    },
    /// The sender withdraws the transfer.
    Cancel {
        /// The transfer.
        transfer: Id16,
    },
    /// The receiver refuses the transfer.
    Decline {
        /// The transfer.
        transfer: Id16,
        /// Why: 1 by user, 2 blocked, 3 no space, 4 quota, 5 too big, or another.
        reason: u64,
    },
    /// The signer does not know what it was sent.
    Unsupported {
        /// The transfer.
        transfer: Id16,
        /// The payload kind or control type it does not know.
        what: u64,
    },
    /// A control of a type this device does not know; only ever received.
    Unknown {
        /// The transfer id of the envelope that carried it.
        envelope: Id16,
        /// Its type.
        ty: u64,
    },
    /// The folders the signer takes files into.
    Folders(Folders),
    /// The signer's newest card.
    Card(Box<SignedCard>),
    /// Tokens to wake the signer with (type 8).
    WakeTokens(Vec<StoredWakeToken>),
    /// What the signer, a phone, lets this PC mint such tokens with (type 14).
    PushRegistration(Box<Registration>),
    /// A relation with a person the signer shares with this device (type 15).
    RelationSync {
        /// The relation.
        shared: Box<SharedRelation>,
        /// The envelope's transfer id, for the `ack`; only read on receipt.
        envelope: Id16,
        /// BLAKE3 of its signed manifest, the same.
        hash: Hash32,
    },
    /// The `guardians` of the signer's owner (type 19), encoded, hex.
    Guardians(Secret),
    /// The token the signer says to send them with from now on (type 21).
    TokenRotate {
        /// The relation.
        relation: Id16,
        /// The token, hex.
        token: Secret,
        /// The higher number wins.
        number: u64,
        /// The envelope's transfer id, for the `ack`; only read on receipt.
        envelope: Id16,
        /// BLAKE3 of its signed manifest, the same.
        hash: Hash32,
    },
    /// The signer removed this device from the relation (type 10).
    Revoked {
        /// The relation that ended.
        relation: Id16,
    },
}

/// Object 0 of a kind-2 envelope carrying `reply` to `peer`, and the envelope's own transfer id.
///
/// # Errors
/// `Usage` for the state; `Proto` for the envelope.
pub fn seal(state: &State, peer: &Peer, reply: &Reply, now: u64) -> Result<(Id16, Vec<u8>), Error> {
    seal_hashed(state, peer, reply, now).map(|(id, _, head)| (id, head))
}

/// [`seal`], with the hash of the manifest too.
pub(crate) fn seal_hashed(
    state: &State,
    peer: &Peer,
    reply: &Reply,
    now: u64,
) -> Result<(Id16, Hash32, Vec<u8>), Error> {
    let control = encode(reply, now);
    let key = state::identity_key(state)?;
    let seal = Seal {
        key: &key,
        to: &peer.prekey,
        tag_key: TagKey::Token(peer.token),
        created: now,
        expires: now + VALID,
    };
    let sealed = seal_control(&seal, control)?;
    let id = sealed.manifest.unverified().transfer_id;
    Ok((id, signed_hash(&sealed.manifest), sealed.head))
}

/// The answer in `bytes` and the paired device that signed it, after every check of [`Opener::open`].
///
/// # Errors
/// `Usage` for the state; `Proto` for anything that is not an answer from a paired device to this one.
pub fn open(state: &State, bytes: &[u8], now: u64) -> Result<(PublicKey, Reply), Error> {
    open_tagged(state, bytes, now).map(|(sender, reply, ..)| (sender, reply))
}

/// The transfer id of an envelope and the hash of its manifest, as an `ack` names them.
pub(crate) type Ids = (Id16, Hash32);

type Heard = (PublicKey, Reply, [u8; 16], Ids, Option<Signed>);

/// [`open`], with the token that tagged it, the envelope's ids and, of an `ack`, what was signed.
pub(crate) fn open_tagged(state: &State, bytes: &[u8], now: u64) -> Result<Heard, Error> {
    let ring = state::prekey_ring(state)?;
    let own = state::device_id_of(state)?;
    let tokens_of = |sender: &PublicKey| {
        let identity = hex::encode(sender);
        match state.heard_devices().find(|d| d.identity == identity) {
            Some(device) => device.heard_tokens(now),
            None => persons::hears(state, sender),
        }
    };
    let opened = open_any(bytes, &ring, &own, tokens_of, now)?;
    let (sender, (envelope, hash), control, token, signed) = opened;
    if !may_say(state, &sender, &token, &control) {
        return Err(ProtoError::Rejected.into());
    }
    let reply = match control {
        Control::Ack(ack) => Reply::Ack {
            transfer: ack.transfer,
            manifest_hash: ack.manifest_hash,
        },
        Control::ChunkRetry(retry) => Reply::Retry {
            transfer: retry.transfer,
            chunks: retry.chunks,
            attempt: retry.attempt,
        },
        Control::Decline(decline) => Reply::Decline {
            transfer: decline.transfer,
            reason: decline.reason,
        },
        Control::Unsupported(unsupported) => Reply::Unsupported {
            transfer: unsupported.transfer,
            what: unsupported.kind_or_type,
        },
        Control::Folders(folders) => Reply::Folders(folders),
        Control::CardUpdate(update) => Reply::Card(Box::new(update.card)),
        Control::WakeTokens(list) => Reply::WakeTokens(stored(&list.tokens)?),
        Control::PushRegistration(message) => {
            Reply::PushRegistration(Box::new(registration::received(message)))
        }
        Control::Revoked(revoked) => Reply::Revoked {
            relation: revoked.relation,
        },
        Control::TokenRotate(rotate) => Reply::TokenRotate {
            relation: rotate.relation,
            token: hex::encode(rotate.token).into(),
            number: rotate.number,
            envelope,
            hash,
        },
        Control::Guardians(list) => Reply::Guardians(hex::encode(list.encode()).into()),
        Control::RelationSync(message) => Reply::RelationSync {
            shared: Box::new(relations::from_wire(&message, &sender).ok_or(ProtoError::Rejected)?),
            envelope,
            hash,
        },
        // Never `unsupported` or `error`: those are known types (§7.3).
        Control::Unknown { ty, .. } => Reply::Unknown { envelope, ty },
        _ => return Err(ProtoError::Rejected.into()),
    };
    Ok((sender, reply, token, (envelope, hash), signed))
}

/// Whether the paired device `sender` may send this control.
fn may_say(state: &State, sender: &PublicKey, token: &[u8; 16], control: &Control) -> bool {
    let identity = hex::encode(sender);
    let Some(device) = state.heard_devices().find(|d| d.identity == identity) else {
        return persons::may_say(state, sender, token, control);
    };
    let nowhere = Path::new("");
    let places = Places {
        inbox: nowhere,
        own: nowhere,
        folders: &[],
    };
    let ty = Some(permissions::type_of(control));
    let device = device.of_token(token);
    permissions::allow(device, KIND_CONTROL, None, ty, &places) != permissions::Verdict::Drop
}

/// The tokens of a `wake-tokens` as they are kept, each with its expiry.
fn stored(tokens: &[Vec<u8>]) -> Result<Vec<StoredWakeToken>, Error> {
    let kept = tokens.iter().map(|bytes| {
        Ok(StoredWakeToken {
            expires: WakeToken::decode(bytes)?.expires,
            bytes: hex::encode(bytes),
        })
    });
    kept.collect()
}

/// Who withdraws which transfer, when `bytes` is a `cancel` to this device from one of `tokens`.
#[must_use]
pub fn open_cancel(
    bytes: &[u8],
    ring: &[(u64, PrekeySecret)],
    own: &Id16,
    tokens: &[(PublicKey, [u8; 16])],
    now: u64,
) -> Option<(PublicKey, Id16)> {
    let tokens_of = |sender: &PublicKey| {
        let theirs = tokens.iter().filter(|(id, _)| id == sender);
        theirs.map(|t| t.1).collect()
    };
    match open_any(bytes, ring, own, tokens_of, now).ok()? {
        (sender, _, Control::Cancel(cancel), ..) => Some((sender, cancel.transfer)),
        _ => None,
    }
}

/// What an answer means for the sender.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The receiver has the file.
    Confirmed,
    /// Send this chunk and all after it again.
    Rewind(u64),
    /// The receiver refused it, for this reason.
    Declined(u64),
    /// The receiver does not know what it was sent.
    Unsupported,
    /// Not about this transfer, or not from its receiver.
    Ignored,
}

/// Reads an object 0 as an answer and who signed it ([`open`]).
pub type Opens<'a> = Box<dyn Fn(&[u8]) -> Option<(PublicKey, Reply)> + Send + Sync + 'a>;

/// The sender's wait for the answers of one transfer.
pub struct Watch<'a> {
    /// The device the transfer was sent to.
    pub peer: PublicKey,
    /// The transfer.
    pub transfer: Id16,
    /// BLAKE3 of the signed manifest sent; `None`, for a hold, counts an `ack` with any.
    pub manifest_hash: Option<Hash32>,
    /// How many chunks it has.
    pub chunks: u64,
    /// How long to wait for an answer after the last object.
    pub wait: Duration,
    /// What was asked for again.
    pub asked: Asked,
    /// Opens an object 0.
    pub open: Opens<'a>,
}

impl Watch<'_> {
    /// What the object 0 in `bytes` means.
    ///
    /// # Errors
    /// As [`Watch::judge`].
    pub fn read(&mut self, bytes: &[u8]) -> Result<Verdict, Error> {
        match (self.open)(bytes) {
            Some((from, reply)) => self.judge(&from, &reply),
            None => Ok(Verdict::Ignored),
        }
    }

    /// What `reply`, signed by `from`, means.
    ///
    /// # Errors
    /// `Usage` when a chunk is asked for a fourth time.
    pub fn judge(&mut self, from: &PublicKey, reply: &Reply) -> Result<Verdict, Error> {
        if *from != self.peer {
            return Ok(Verdict::Ignored);
        }
        match reply {
            Reply::Ack {
                transfer,
                manifest_hash,
            } if *transfer == self.transfer
                && self.manifest_hash.is_none_or(|sent| sent == *manifest_hash) =>
            {
                Ok(Verdict::Confirmed)
            }
            Reply::Retry {
                transfer,
                chunks,
                attempt,
            } if *transfer == self.transfer => {
                if self.asked.is_old(chunks, *attempt) {
                    Ok(Verdict::Ignored)
                } else {
                    self.asked.note(*attempt);
                    self.again(chunks)
                }
            }
            Reply::Decline { transfer, reason } if *transfer == self.transfer => {
                Ok(Verdict::Declined(*reason))
            }
            Reply::Unsupported { transfer, .. } if *transfer == self.transfer => {
                Ok(Verdict::Unsupported)
            }
            _ => Ok(Verdict::Ignored),
        }
    }

    fn again(&mut self, chunks: &[u64]) -> Result<Verdict, Error> {
        let mut first = None;
        for &chunk in chunks.iter().filter(|c| (1..=self.chunks).contains(*c)) {
            let times = self.asked.times.entry(chunk).or_default();
            if *times >= RETRIES {
                return Err(Error::Usage(format!(
                    "the recipient rejected block {chunk} even after {RETRIES} retries: send abandoned"
                )));
            }
            *times += 1;
            first = Some(first.map_or(chunk, |f: u64| f.min(chunk)));
        }
        Ok(first.map_or(Verdict::Ignored, Verdict::Rewind))
    }
}

#[cfg(test)]
mod tests;
