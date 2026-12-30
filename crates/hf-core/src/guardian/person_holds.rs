//! What a PC keeps for the people its owner's phone shared (wire.md §5.2 rule 1(b)): who may have it
//! hold, how much, which of their offers it fetches, and when what it holds goes.

use std::collections::HashMap;

use hf_proto::common::{Hash32, Id16, PublicKey};
use hf_proto::holder::HoldInstructions;
use hf_proto::identity::card::SignedCard;
use hf_proto::limits::HEAD_MAX;
use hf_proto::relay::PipeOffer;
use hf_transport_relay::token_hash;

use super::store;
use crate::api::Core;
use crate::control::Reply;
use crate::state::{self, SharedRelation, State, Store};

const MIB: u64 = 1024 * 1024;

/// The most all people's holds together may promise, and one person's.
const TOGETHER: u64 = 2048 * MIB;
const ONE: u64 = 1024 * MIB;

/// The most holds of one person.
const HOLDS: usize = 32;

/// The most bytes fetched over the relay from one person in a day.
const RELAY_DAY: u64 = 100 * MIB;

/// The most objects 0 fetched with one shared token in a day.
const HEADS_DAY: u32 = 200;

/// What was fetched from people today, in memory only.
#[derive(Default)]
pub(crate) struct Daily {
    day: u64,
    bytes: HashMap<PublicKey, u64>,
    heads: HashMap<Hash32, u32>,
}

impl Daily {
    fn roll(&mut self, now: u64) {
        let day = now / (24 * 3600);
        if day != self.day {
            *self = Daily {
                day,
                ..Daily::default()
            };
        }
    }

    /// What `who` may still send over the relay today.
    pub(crate) fn left(&mut self, who: &PublicKey, now: u64) -> u64 {
        self.roll(now);
        RELAY_DAY.saturating_sub(self.bytes.get(who).copied().unwrap_or(0))
    }

    /// Counts `length` bytes of `who`, when they fit today.
    fn take(&mut self, who: &PublicKey, length: u64, now: u64) -> bool {
        if length > self.left(who, now) {
            return false;
        }
        *self.bytes.entry(*who).or_default() += length;
        true
    }

    /// Counts an object 0 of the token `hash`, when one more fits today.
    fn head(&mut self, hash: &Hash32, now: u64) -> bool {
        self.roll(now);
        let count = self.heads.entry(*hash).or_default();
        let fits = *count < HEADS_DAY;
        *count += u32::from(fits);
        fits
    }
}

/// Whether a hold of `total` bytes from `sender` fits beside those people already have, each its
/// signer and what it promised.
pub(super) fn within_caps(held: &[(PublicKey, u64)], sender: &PublicKey, total: u64) -> bool {
    let theirs = held.iter().filter(|(who, _)| who == sender);
    let (count, bytes) = theirs.fold((0, 0u64), |(n, sum), (_, size)| {
        (n + 1, sum.saturating_add(*size))
    });
    let all = held
        .iter()
        .fold(0u64, |sum, (_, size)| sum.saturating_add(*size));
    count < HOLDS && bytes.saturating_add(total) <= ONE && all.saturating_add(total) <= TOGETHER
}

/// Where the relation behind a person's hold stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Standing {
    Live,
    /// Not heard of for too long: nothing is done with it, and nothing deleted.
    Stale,
    /// Ended, removed or never there.
    Gone,
}

fn identity_of(shared: &SharedRelation) -> Option<PublicKey> {
    let card = SignedCard::decode(&hex::decode(shared.card.as_str()).ok()?).ok()?;
    Some(card.unverified().identity)
}

/// The relation by which `sender` may have `target`, an own device, sent what this PC holds.
pub(super) fn standing(
    state: &State,
    sender: &PublicKey,
    target: &PublicKey,
    now: u64,
) -> Standing {
    let target = hex::encode(target);
    if state.own_device(&target).is_none() {
        return Standing::Gone;
    }
    let shared = state.shared.iter();
    let mut theirs = shared
        .filter(|s| s.active && s.accepted && s.from == target)
        .filter(|s| identity_of(s) == Some(*sender))
        .peekable();
    if theirs.peek().is_none() {
        Standing::Gone
    } else if theirs.any(|s| s.heard_lately(now)) {
        Standing::Live
    } else {
        Standing::Stale
    }
}

/// The token the phone takes from `sender` now: a hold may carry one rotated since.
pub(super) fn token_now(state: &State, sender: &PublicKey, target: &PublicKey) -> Option<[u8; 16]> {
    let target = hex::encode(target);
    let mut theirs = state.shared.iter().filter(|s| s.active && s.from == target);
    let shared = theirs.find(|s| identity_of(s) == Some(*sender))?;
    state::token(&shared.token_from_peer).ok()
}

/// Whether the relation of the person `sender` with the own device `target`, both hex, is not over.
pub(crate) fn stands(state: &State, sender: &str, target: &str, now: u64) -> bool {
    let key = |of: &str| PublicKey::try_from(hex::decode(of).ok()?).ok();
    let both = key(sender).zip(key(target));
    both.is_some_and(|(sender, target)| standing(state, &sender, &target, now) != Standing::Gone)
}

/// Whether `hold`, a `person`'s or an own device's, is of somebody who is gone from `state`.
fn over(state: &State, hold: &HoldInstructions, person: bool, now: u64) -> bool {
    let target = hold.target.unverified().identity;
    if person {
        return standing(state, &hold.sender, &target, now) == Standing::Gone;
    }
    let mine = |identity: PublicKey| state.own_device(&hex::encode(identity)).is_some();
    !mine(hold.sender) || !mine(target)
}

/// Deletes the hold of `transfer` when its signer or its target is gone from `state`; whether it is. Asked again
/// before each delivery: a removed device, perhaps a stolen one, gets nothing more from here.
pub(super) fn dropped(core: &Core, state: &State, transfer: Id16, person: bool) -> bool {
    let Some((hold, spool)) = store::load(core, transfer) else {
        return false;
    };
    if !over(state, &hold, person, state::now()) {
        return false;
    }
    let sender = hex::encode(hold.sender);
    // What cannot be removed now is tried again.
    if spool.remove().is_ok() && !person && state.own_device(&sender).is_some() {
        // It counts on this one, which takes it back.
        let reason = super::REFUSED;
        drop(core.say_to(vec![sender], &Reply::Decline { transfer, reason }));
    }
    true
}

/// Deletes the holds of devices and people who are gone from `state`, and what is owed to them.
pub(crate) fn prune(core: &Core, state: &State) {
    core.purge_owed(state);
    for (path, id) in store::entries(core) {
        if let Some(id) = id {
            dropped(core, state, id, store::for_person(&path));
        }
    }
}

/// What to do with an offer made with a shared token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Offer {
    Fetch,
    Leave,
    /// A chunk whose hold may still be being written.
    NotYet,
}

impl Core {
    /// What the PC does with `offer`, made with a shared token: an object 0 of a head's size, or a
    /// chunk a kept hold of that person has room for. Nothing else is fetched.
    pub(crate) fn judge_offer(&self, offer: &PipeOffer) -> Offer {
        let Ok(state) = self.inner.store.load() else {
            return Offer::Leave;
        };
        let now = state::now();
        let who = state
            .shared
            .iter()
            .filter(|s| s.active && s.accepted && s.heard_lately(now))
            .find(|s| {
                let token = state::token(&s.token_from_peer);
                token.is_ok_and(|t| token_hash(&t) == offer.token_hash)
            })
            .and_then(identity_of);
        let Some(who) = who.filter(|_| self.inner.sharing.is_open()) else {
            return Offer::Leave;
        };
        let fits = if offer.n == 0 {
            offer.length <= HEAD_MAX && self.inner.sharing.daily().head(&offer.token_hash, now)
        } else if !store::has(self, offer.transfer) {
            return Offer::NotYet;
        } else {
            store::load(self, offer.transfer).is_some_and(|(hold, spool)| {
                hold.sender == who
                    && offer.n < hold.objects
                    && !spool.has(offer.n)
                    && offer.length <= hold.total_bytes.saturating_sub(spool.bytes())
            })
        };
        if fits && self.inner.sharing.daily().take(&who, offer.length, now) {
            Offer::Fetch
        } else {
            Offer::Leave
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: PublicKey = [1; 32];
    const Q: PublicKey = [2; 32];

    #[test]
    fn one_person_cannot_use_the_space_of_my_devices() {
        assert!(within_caps(&[], &P, ONE));
        assert!(!within_caps(&[], &P, ONE + 1));
        assert!(!within_caps(&[(P, ONE)], &P, 1));
        // Persons together, whoever they are.
        assert!(within_caps(&[(P, ONE)], &Q, ONE));
        assert!(!within_caps(&[(P, ONE), (Q, ONE)], &[3; 32], 1));
        assert!(within_caps(&vec![(P, 1); HOLDS - 1], &P, 1));
        assert!(!within_caps(&vec![(P, 1); HOLDS], &P, 1));
    }

    #[test]
    fn what_a_person_sends_over_the_relay_has_a_day() {
        let mut daily = Daily::default();
        assert!(daily.take(&P, RELAY_DAY, 10));
        assert!(!daily.take(&P, 1, 20));
        assert!(daily.take(&Q, 1, 20));
        assert!(daily.take(&P, 1, 24 * 3600));
        assert!((0..HEADS_DAY).all(|_| daily.head(&[4; 32], 24 * 3600)));
        assert!(!daily.head(&[4; 32], 24 * 3600));
    }
}
