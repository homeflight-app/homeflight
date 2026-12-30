//! Relations with people shared among the user's devices (wire.md §3.5 rule 4): the counter, the wire
//! form and what a PC does with what its owner's phone says.

use hf_proto::common::{Ext, Id16, PublicKey};
use hf_proto::identity::card::SignedCard;
use hf_proto::identity::contact_view::RelationSync;
use hf_proto::pairing::Grant;

use crate::state::{Device, Secret, SharedGrant, SharedRelation, State, token};

/// The most relations one own device may have here, ended ones included.
const PER_SHARER: usize = 64;

/// The most relations kept here.
const IN_ALL: usize = 256;

/// The longest card kept, in hex.
const CARD_MAX: usize = 2 * 8 * 1024;

/// The relation type "person" (key 3).
const PERSON: u64 = 2;

/// The counter after `stored`. The clock is in it so that a phone restored from a backup catches up.
pub(crate) fn next(stored: u64, now: u64) -> u64 {
    stored.saturating_add(1).max(now)
}

/// Numbers a change of the relation with `device`, to be saved with it.
pub(crate) fn changed(device: &mut Device) {
    if !device.is_own() {
        device.sync_counter = next(device.sync_counter, crate::state::now());
    }
}

/// What a `relation-sync` did to the state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Merge {
    /// Changed: save, then `ack`.
    Saved,
    /// Nothing to change: `ack`.
    Held,
    /// No room: no `ack`.
    Full,
    /// Not the sender's to say: no `ack`.
    Dropped,
}

/// An active entry not heard of for this long is deleted.
const FORGOTTEN: u64 = 14 * 24 * 3600;

/// Stamps the entries from before this was kept and deletes the active ones the phone no longer says.
/// Returns whether the state changed.
pub(crate) fn age(state: &mut State, now: u64) -> bool {
    let mut changed = false;
    for shared in state.shared.iter_mut().filter(|s| s.heard == 0) {
        shared.heard = now;
        changed = true;
    }
    let before = state.shared.len();
    let shared = &mut state.shared;
    shared.retain(|s| !s.active || now < s.heard.saturating_add(FORGOTTEN));
    changed || state.shared.len() != before
}

/// Applies what `new.from` says. An ended relation stays ended, whatever the counters.
pub(crate) fn merge(state: &mut State, mut new: SharedRelation) -> Merge {
    if state.own_device(&new.from).is_none() {
        return Merge::Dropped;
    }
    if !new.active {
        new.card = Secret::default();
        new.token_to_peer = Secret::default();
        new.token_from_peer = Secret::default();
        new.grant = None;
        new.accepted = false;
    } else if new.card.len() > CARD_MAX {
        return Merge::Dropped;
    }
    let held = state.shared.iter_mut();
    let mut held = held.filter(|s| s.relation == new.relation);
    let Some(held) = held.next() else {
        return add(state, new);
    };
    if held.from != new.from {
        return Merge::Dropped;
    }
    if !held.active || (new.active && new.counter <= held.counter) {
        return Merge::Held;
    }
    *held = new;
    Merge::Saved
}

/// A relation not held yet. Over a limit, only an active one takes the place of the oldest ended one of
/// the same sharer; an ended one is forgotten, as there is nothing here to end.
fn add(state: &mut State, new: SharedRelation) -> Merge {
    let theirs = state.shared.iter().filter(|s| s.from == new.from).count();
    if theirs >= PER_SHARER || state.shared.len() >= IN_ALL {
        if !new.active {
            return Merge::Held;
        }
        let ended = state.shared.iter().enumerate();
        let ended = ended.filter(|(_, s)| s.from == new.from && !s.active);
        let Some((oldest, _)) = ended.min_by_key(|(_, s)| s.counter) else {
            return Merge::Full;
        };
        state.shared.remove(oldest);
    }
    state.shared.push(new);
    Merge::Saved
}

/// The control map of `shared`; `None` when its card or a token does not read.
pub(crate) fn to_wire(shared: &SharedRelation) -> Option<Vec<u8>> {
    let card = SignedCard::decode(&hex::decode(shared.card.as_str()).ok()?).ok()?;
    let zero_or = |text: &str| {
        if shared.active {
            token(text).ok()
        } else {
            Some([0; 16])
        }
    };
    let message = RelationSync {
        relation: shared.relation,
        relation_type: PERSON,
        card,
        token_to_peer: zero_or(&shared.token_to_peer)?,
        token_from_peer: zero_or(&shared.token_from_peer)?,
        grant: shared.grant.as_ref().map(|g| Grant {
            folder: g.folder,
            label: g.label.clone(),
            ext: Ext::default(),
        }),
        active: shared.active,
        counter: shared.counter,
        accepted: shared.accepted,
        ext: Ext::default(),
    };
    Some(message.encode())
}

/// What `from` said, as it is kept; `None` unless it is about a person (key 3).
pub(crate) fn from_wire(message: &RelationSync, from: &PublicKey) -> Option<SharedRelation> {
    (message.relation_type == PERSON).then(|| SharedRelation {
        from: hex::encode(from),
        relation: message.relation,
        card: hex::encode(message.card.encode()).into(),
        token_to_peer: hex::encode(message.token_to_peer).into(),
        token_from_peer: hex::encode(message.token_from_peer).into(),
        grant: message.grant.as_ref().map(|g| SharedGrant {
            folder: g.folder,
            label: g.label.clone(),
        }),
        active: message.active,
        counter: message.counter,
        accepted: message.accepted,
        heard: 0,
    })
}

/// The relation id a hex string holds.
pub(crate) fn id_of(text: &str) -> Option<Id16> {
    Id16::try_from(hex::decode(text).ok()?).ok()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
