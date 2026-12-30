//! Removing one of the user's own PCs rotates the tokens it knew (wire.md §3.5 rule 6): each person
//! gets a new one to send with (`token-rotate`). The relay serves the one before no more, as the removed PC
//! has it; what the person tagged with it and arrives by another way is taken for a week.

use std::collections::HashSet;

use hf_proto::common::{Hash32, Id16, PublicKey};
use hf_transport_relay::token_hash;

use crate::api::Core;
use crate::control::Reply;
use crate::error::Error;
use crate::relations;
use crate::service::queue::Claim;
use crate::state::{self, Device, OldToken, Secret, State, Store};

/// How long a replaced token is taken from a person who has not used the new one.
const KEPT: u64 = 7 * 24 * 3600;

/// The most replaced tokens kept for one person.
const MOST: usize = 8;

/// Issues a new token for every person the removed PC may have known, to be saved before it is said.
pub(crate) fn rotate(state: &mut State, now: u64) -> Result<(), Error> {
    let people = state.devices.iter_mut();
    // One never shared (counter 0) reached no PC.
    for person in people.filter(|d| !d.is_own() && !d.ended_by_peer && d.sync_counter > 0) {
        let mut token = [0; 16];
        getrandom::fill(&mut token).map_err(|e| Error::Io(std::io::Error::other(e)))?;
        replace(person, token, now);
    }
    Ok(())
}

/// Has the token issued to `device` taken for a while more, once another one takes its place.
pub(crate) fn keep_issued(device: &mut Device, now: u64) {
    device.old_issued.retain(|old| old.until > now);
    device.old_issued.push(OldToken {
        token: Secret::from(device.issued.clone()),
        until: now.saturating_add(KEPT),
        retired: false,
    });
    let over = device.old_issued.len().saturating_sub(MOST);
    device.old_issued.drain(..over);
}

fn replace(person: &mut Device, token: [u8; 16], now: u64) {
    keep_issued(person, now);
    // The rings for one they never heard of count on: several removals in a row ring no more than one.
    if person.rotate_acked >= person.issued_number {
        person.rotate_rings = 0;
    }
    person.issued = hex::encode(token);
    person.issued_number = relations::next(person.issued_number, now);
    // The list of PCs goes again too, though its cards may not have changed.
    person.guardians_at = 0;
    relations::changed(person);
}

/// Takes the token `person` says to use toward them; `None` for an older number than the one held,
/// else whether it is new here.
fn take(person: &mut Device, token: &str, number: u64) -> Option<bool> {
    if number < person.token_number {
        return None;
    }
    let new = number > person.token_number;
    if new {
        token.clone_into(&mut person.token);
        person.token_number = number;
        // This user's PCs learn it by `relation-sync`.
        relations::changed(person);
    }
    Some(new)
}

/// The hashes no longer to be served: the replaced ones.
fn over(state: &State) -> Vec<Hash32> {
    let olds = state.devices.iter().flat_map(|d| &d.old_issued);
    olds.filter_map(|old| state::token(&old.token).ok())
        .map(|token| token_hash(&token))
        .collect()
}

impl Core {
    /// Sends the persons of `peers`, just heard, or all, the rotation they have not shown they heard, also one
    /// that left: the relay may have taken it for a receiver whose round was ending. It goes on
    /// for as long as that takes: the token this device sends with does not change, so a person who
    /// comes back after the week is still told.
    pub(crate) async fn tell_rotations(&self, peers: Option<&HashSet<String>>) {
        self.drop_old_tokens().await;
        let Ok(state) = self.inner.store.load() else {
            return;
        };
        let now = state::now();
        let mut sends = self.inner.sends.lock().await;
        let due = state
            .devices
            .iter()
            .filter(|d| !d.is_own() && !d.ended_by_peer && d.issued_number > d.rotate_acked);
        for person in due {
            // Not one rotated again meanwhile: that goes at once.
            let what = format!("rotate {} {}", person.identity, person.issued_number);
            if peers.is_none_or(|peers| peers.contains(&person.identity))
                && let Some(claim) = self.claim(&format!("rotate {}", person.identity))
                && self.inner.waits.take(&what, peers.is_some(), now)
            {
                let to = person.identity.clone();
                sends.spawn(self.clone().tell_rotation(claim, to, what));
            }
        }
    }

    /// Has the relay forget the hashes that are over, and drops the tokens a week old.
    async fn drop_old_tokens(&self) {
        let relay = self.inner.links.borrow().as_ref().and_then(|l| l.relay());
        let Some(relay) = relay else { return };
        let _changes = self.inner.changes.lock().await;
        let Ok(mut state) = self.inner.store.load() else {
            return;
        };
        let now = state::now();
        let gone = over(&state);
        if gone.is_empty() {
            return;
        }
        relay.register_tokens(&[], &gone);
        let mut dropped = false;
        for device in &mut state.devices {
            let before = device.old_issued.len();
            device.old_issued.retain(|old| now < old.until);
            dropped |= before != device.old_issued.len();
        }
        if dropped {
            // Not saved, they are only dropped later.
            let _ = self.inner.store.save(&state);
        }
    }

    /// One try. A person whose phone sleeps is rung: they cannot ask for a wake token with the old one.
    async fn tell_rotation(self, _claim: Claim, to: String, what: String) {
        let round = self.inner.links.borrow().clone();
        if self.say(&to, |s| self.rotation_of(s, &to)).await.is_some() {
            return;
        }
        if self.wake_to_tell(&to).await {
            let of = |state: &State| self.rotation_of(state, &to);
            let _ = self.say_noting(&to, true, of, |_, _, _| {}).await;
        } else if self.other_round(round.as_ref()) {
            self.inner.waits.forget(&what);
        }
    }

    /// The rotation to say to the person `to`, and its number.
    fn rotation_of(&self, state: &State, to: &str) -> Option<(u64, Reply)> {
        let mut devices = state.devices.iter();
        let person = devices.find(|d| d.identity == to && !d.ended_by_peer)?;
        // Registered before it is said: the person uses it at once.
        if let Some(relay) = self.inner.links.borrow().as_ref().and_then(|l| l.relay()) {
            let token = state::token(&person.issued).ok()?;
            relay.register_tokens(&[token_hash(&token)], &[]);
        }
        let reply = Reply::TokenRotate {
            relation: relations::id_of(&person.relation)?,
            token: Secret::from(person.issued.clone()),
            number: person.issued_number,
            envelope: Id16::default(),
            hash: Hash32::default(),
        };
        Some((person.issued_number, reply))
    }

    /// Something of `from` was tagged with `token`: when it is the new one, they have it.
    pub(crate) fn heard_token(&self, state: &State, from: &PublicKey, token: [u8; 16]) {
        let from = hex::encode(from);
        self.heard_next(state, &from, token);
        let waits = state.devices.iter().any(|d| {
            d.identity == from
                && d.issued_number > d.rotate_acked
                && state::token(&d.issued).is_ok_and(|t| t == token)
        });
        if waits {
            // Not awaited by the receive loop: the lock may be held by a send that waits for it.
            self.aside(self.clone().used_new(from, token));
        }
    }

    async fn used_new(self, from: String, token: [u8; 16]) {
        let changes = self.inner.changes.lock().await;
        let Ok(mut state) = self.inner.store.load() else {
            return;
        };
        let mut people = state.devices.iter_mut();
        let person = people
            .find(|d| d.identity == from && state::token(&d.issued).is_ok_and(|t| t == token));
        let Some(person) = person else { return };
        person.rotate_acked = person.issued_number;
        for old in &mut person.old_issued {
            old.retired = true;
        }
        if self.inner.store.save(&state).is_err() {
            return;
        }
        drop(changes);
        self.drop_old_tokens().await;
    }

    /// Keeps the token of a `token-rotate` of the person `from`, and `ack`s it with that token.
    pub(crate) async fn take_rotation(self, from: PublicKey, rotation: Reply) {
        let Reply::TokenRotate {
            relation,
            token,
            number,
            envelope,
            hash,
        } = rotation
        else {
            return;
        };
        let identity = hex::encode(from);
        let relation = hex::encode(relation);
        let changes = self.inner.changes.lock().await;
        let Ok(mut state) = self.inner.store.load() else {
            return;
        };
        let mut people = state.devices.iter_mut();
        let person = people.find(|d| {
            d.identity == identity && !d.is_own() && !d.ended_by_peer && d.relation == relation
        });
        let Some(new) = person.and_then(|p| take(p, &token, number)) else {
            return;
        };
        if new && self.inner.store.save(&state).is_err() {
            return;
        }
        drop(changes);
        let ack = Reply::Ack {
            transfer: envelope,
            manifest_hash: hash,
        };
        // Lost, the other side says the rotation again.
        let _ = self.say(&identity, |_| Some((number, ack))).await;
        if new {
            self.inner.queue.back.notify_one();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 24 * 3600;

    fn person() -> Device {
        Device {
            issued: hex::encode([1; 16]),
            sync_counter: 1,
            ..Device::default()
        }
    }

    #[test]
    fn an_older_rotation_is_ignored() {
        let mut contact = person();
        assert_eq!(take(&mut contact, "22", 5), Some(true));
        assert_eq!(take(&mut contact, "11", 4), None);
        assert_eq!(take(&mut contact, "33", 5), Some(false));
        assert_eq!(contact.token, "22");
    }

    #[test]
    fn removals_in_a_row_do_not_ring_from_the_start() {
        let mut contact = person();
        replace(&mut contact, [2; 16], 10 * DAY);
        contact.rotate_rings = 3;
        replace(&mut contact, [3; 16], 11 * DAY);
        assert_eq!(contact.rotate_rings, 3);
        contact.rotate_acked = contact.issued_number;
        replace(&mut contact, [4; 16], 12 * DAY);
        assert_eq!(contact.rotate_rings, 0);
    }

    #[test]
    fn two_removals_only_raise_the_number_and_keep_both_for_a_week() {
        let mut contact = person();
        replace(&mut contact, [2; 16], 10 * DAY);
        let first = contact.issued_number;
        // The clock went back.
        replace(&mut contact, [3; 16], 9 * DAY);
        assert!(contact.issued_number > first);
        let all = vec![[3; 16], [1; 16], [2; 16]];
        assert_eq!(contact.heard_tokens(11 * DAY), all);
        assert_eq!(contact.registered_tokens(), [[3; 16]]);
        contact.old_issued[0].retired = true;
        assert_eq!(contact.known_tokens(11 * DAY), [[3; 16], [2; 16]]);
        assert_eq!(contact.heard_tokens(11 * DAY), all);
        assert_eq!(contact.heard_tokens(17 * DAY), [[3; 16]]);
    }
}
