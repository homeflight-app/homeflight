//! The control map each [`Reply`] travels as (wire.md §7.2).

use hf_proto::common::{Ext, Hash32, Id16};
use hf_proto::control::{
    Ack, Cancel, CardUpdate, ChunkRetry, Decline, Revoked, Unsupported, WakeTokens,
};
use hf_proto::identity::card::SignedCard;
use hf_proto::identity::contact_view::TokenRotate;

use super::{BY_USER, Reply};
use crate::push::registration;
use crate::relations;
use crate::state::{self, Secret, StoredWakeToken};

/// The control map of `reply`.
pub(super) fn encode(reply: &Reply, now: u64) -> Vec<u8> {
    match reply {
        Reply::Ack {
            transfer,
            manifest_hash,
        } => ack(*transfer, *manifest_hash, None, now),
        Reply::Receipt {
            transfer,
            manifest_hash,
            signed,
        } => ack(*transfer, *manifest_hash, Some(signed.clone()), now),
        Reply::Retry {
            transfer,
            chunks,
            attempt,
        } => ChunkRetry {
            transfer: *transfer,
            chunks: chunks.clone(),
            attempt: *attempt,
            ext: Ext::default(),
        }
        .encode(),
        Reply::Cancel { transfer } => cancel(*transfer),
        Reply::Decline { transfer, reason } => Decline {
            transfer: *transfer,
            reason: *reason,
            ext: Ext::default(),
        }
        .encode(),
        Reply::Unsupported { transfer, what }
        | Reply::Unknown {
            envelope: transfer,
            ty: what,
        } => Unsupported {
            transfer: *transfer,
            kind_or_type: *what,
            ext: Ext::default(),
        }
        .encode(),
        Reply::Folders(folders) => folders.encode(),
        Reply::Card(card) => CardUpdate {
            card: SignedCard::clone(card),
            ext: Ext::default(),
        }
        .encode(),
        Reply::WakeTokens(tokens) => wake_tokens(tokens),
        Reply::PushRegistration(held) => registration::message(held).encode(),
        // Checked to read before it is built; an empty map is refused by whoever gets it.
        Reply::RelationSync { shared, .. } => relations::to_wire(shared).unwrap_or_default(),
        Reply::TokenRotate {
            relation,
            token,
            number,
            ..
        } => rotation(*relation, token, *number),
        // Checked to read before it is built, as a relation is.
        Reply::Guardians(list) => hex::decode(list.as_str()).unwrap_or_default(),
        Reply::Revoked { relation } => revoked(*relation, now),
    }
}

fn ack(transfer: Id16, manifest_hash: Hash32, receipt: Option<Vec<u8>>, received: u64) -> Vec<u8> {
    Ack {
        transfer,
        manifest_hash,
        received,
        receipt,
        ext: Ext::default(),
    }
    .encode()
}

fn rotation(relation: Id16, token: &Secret, number: u64) -> Vec<u8> {
    TokenRotate {
        relation,
        // Checked to read before it is built.
        token: state::token(token).unwrap_or_default(),
        number,
        ext: Ext::default(),
    }
    .encode()
}

fn wake_tokens(tokens: &[StoredWakeToken]) -> Vec<u8> {
    WakeTokens {
        tokens: tokens
            .iter()
            .filter_map(|t| hex::decode(&t.bytes).ok())
            .collect(),
        ext: Ext::default(),
    }
    .encode()
}

fn cancel(transfer: Id16) -> Vec<u8> {
    Cancel {
        transfer,
        reason: BY_USER,
        ext: Ext::default(),
    }
    .encode()
}

fn revoked(relation: Id16, at: u64) -> Vec<u8> {
    Revoked {
        relation,
        at,
        ext: Ext::default(),
    }
    .encode()
}
