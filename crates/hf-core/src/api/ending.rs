//! The end of a relation (wire.md §3.5 rule 3): the user removes a person or an own device, or they removed
//! this one. What this side says of it is saved first and only then goes out.

use hf_delivery::SendState;
use hf_proto::common::{Id16, PublicKey};
use hf_transport_relay::token_hash;
use tokio::sync::mpsc;

use super::{Core, Direction, Event, device_of};
use crate::control::Reply;
use crate::error::Error;
use crate::guardian::{guardians_of, person_holds};
use crate::history::finished;
use crate::parked;
use crate::push::registration::mobile;
use crate::relations;
use crate::replies::{Answer, Replier};
use crate::service::links::Wire;
use crate::service::pending;
use crate::service::queue::{Claim, tid};
use crate::service::rotation;
use crate::state::{self, Device, Ending, PairKind, Secret, State, Store};
use crate::transfers::waiting;

/// The most ended relations kept.
const KEPT: usize = 64;

impl Core {
    /// What follows the save of the end with the own device `gone`.
    pub(super) fn parted_own(&self, gone: &str, state: &State) {
        // The receive loop starts again at once, also in the middle of a transfer: its round has the old token.
        let ends = &self.inner.ends;
        ends.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.forget_told(gone);
        person_holds::prune(self, state);
        self.inner.changed.send_replace(());
    }

    /// Ends the relation with the person at `at`. The caller holds the changes lock.
    pub(crate) async fn end_relation(&self, mut state: State, at: usize) -> Result<(), Error> {
        let before = state.clone();
        let device = state.devices.remove(at);
        // The other side has one of them.
        for device in std::iter::once(&device).chain(device.next.as_deref()) {
            if let Some(relation) = relations::id_of(&device.relation) {
                state.ended.push(relation);
                keep_ending(&mut state, device, relation);
            }
        }
        // Before the save, so that the receive loop writes nothing more with this relation's token.
        self.inner
            .ends
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.inner.store.save(&state)?;
        self.inner.changed.send_replace(());
        self.unregister(&device);
        self.tell_ended().await;
        self.end_all_with(&before, &device.identity).await;
        let dirs = std::iter::once(&device.inbox_dir).chain(&device.old_inbox_dirs);
        for dir in dirs.filter(|d| !d.is_empty()) {
            let theirs = self.inner.options.inbox.join(dir);
            for transfer in parked::list(&theirs) {
                parked::delete(&theirs, &transfer);
            }
        }
        self.inner.options.events.on_event(Event::Destinations);
        Ok(())
    }

    /// Ends what was under way with the device `gone`, which the user removed and the state `before` has.
    pub(super) async fn end_all_with(&self, before: &State, gone: &str) {
        let now = state::now();
        let to = SendState::Cancelled(now);
        self.end_sends(before, gone, &to).await;
        self.drop_waiting(gone, &SendState::Declined(now));
    }

    /// Has the relay refuse the person's next `PUT`, without waiting for the next connection.
    fn unregister(&self, device: &Device) {
        let relay = self.inner.links.borrow().as_ref().and_then(|l| l.relay());
        if let Some(relay) = relay {
            let tokens = device.registered_tokens();
            relay.register_tokens(&[], &tokens.iter().map(token_hash).collect::<Vec<_>>());
        }
    }

    /// Ends as `to` every unfinished send to the device `identity`, and has whoever holds one let it go; the
    /// state `before` its pair ended says who may.
    async fn end_sends(&self, before: &State, identity: &str, to: &SendState) {
        if let Ok(state) = self.inner.store.load() {
            self.purge_owed(&state);
        }
        let mut records = self.history().list(state::now());
        records.retain(|r| {
            r.direction == Direction::Sent && !finished(&r.state) && device_of(&r.peer) == identity
        });
        for record in records {
            let Ok(id) = tid(&record.id) else { continue };
            crate::service::set_state(self, id, to.clone());
            self.halt(&record.id).await;
            let guards = guardians_of(before).into_iter().map(hex::encode);
            let holder = record.outbox.and_then(|o| o.held_by);
            let mut guards: Vec<String> = guards.chain(holder).collect();
            guards.sort();
            guards.dedup();
            guards.retain(|to| to != identity && before.own_device(to).is_some());
            self.owe_cancel(id, guards);
            self.withdraw_parting(before, id, &record.peer);
            self.forget(id);
        }
    }

    /// Deletes the first sends of `identity` that wait for the user, listed as `to`.
    fn drop_waiting(&self, identity: &str, to: &SendState) {
        for entry in waiting::list(&self.waiting_dir()) {
            if hex::encode(entry.sender) == identity {
                let _ = std::fs::remove_file(&entry.path);
                self.end_waiting(&entry.transfer, to.clone());
            }
        }
    }

    /// Marks the device that says it removed this one from `relation`, which only it can sign; its other
    /// relations, and everyone else's, stay.
    pub(crate) async fn take_revoked(self, from: PublicKey, relation: Id16) {
        let _changes = self.inner.changes.lock().await;
        let Ok(mut state) = self.inner.store.load() else {
            return;
        };
        let before = state.clone();
        let (from, relation) = (hex::encode(from), hex::encode(relation));
        // Of one this side never knew that they had: nothing is left to say. `heard` does not take it for a sign
        // that the pair was made.
        let halves = state.half.len();
        state
            .half
            .retain(|d| d.relation != relation || d.identity != from);
        if state.half.len() < halves {
            let _ = self.inner.store.save(&state);
            return;
        }
        // Of one not in its place yet: they had it.
        let mut devices = state.devices.iter();
        let next = devices.find_map(|d| d.next.as_ref().filter(|_| d.identity == from));
        if next.is_some_and(|next| next.relation == relation) {
            pending::promote(&mut state, &from);
        }
        let person = state
            .devices
            .iter_mut()
            .find(|d| d.identity == from && d.relation == relation && !d.ended_by_peer);
        let Some(person) = person else { return };
        let own = person.is_own();
        person.ended_by_peer = true;
        person.wake_tokens.clear();
        person.guardians = Secret::default();
        person.guardians_sent = Secret::default();
        relations::changed(person);
        if own {
            person.push_registration = None;
            // One line of it is enough to say so.
            person.folders.clear();
            let platform = person.platform;
            if part_own(&mut state, &from, platform).is_err() {
                return;
            }
        }
        if self.inner.store.save(&state).is_err() {
            return;
        }
        if own {
            self.parted_own(&from, &state);
        }
        let declined = SendState::Declined(state::now());
        self.end_sends(&before, &from, &declined).await;
        self.drop_waiting(&from, &SendState::Cancelled(state::now()));
        self.inner.queue.back.notify_one();
        self.inner.options.events.on_event(Event::Destinations);
    }

    /// Tries to send `revoked` to those who have not had it, for as long as [`Ending::told_until`] says and
    /// each less and less often.
    pub(crate) async fn tell_ended(&self) {
        let Ok(state) = self.inner.store.load() else {
            return;
        };
        let now = state::now();
        let due = state.ending.into_iter();
        let due = due.filter(|e| !e.token.is_empty() && now < e.told_until());
        let mut sends = self.inner.sends.lock().await;
        for ending in due {
            let what = format!("revoked {}", hex::encode(ending.relation));
            if let Some(claim) = self.claim(&what)
                && self.inner.waits.take(&what, false, now)
            {
                sends.spawn(self.clone().tell_one(claim, ending, what));
            }
        }
    }

    /// One try; what does not arrive goes at a later look.
    async fn tell_one(self, claim: Claim, ending: Ending, what: String) {
        let Ok(links) = Wire::Service(self.inner.links.subscribe()).links().await else {
            return self.inner.waits.forget(&what);
        };
        let Ok(mut state) = self.inner.store.load() else {
            return;
        };
        let to = hex::decode(&ending.identity).ok();
        let to = to.and_then(|id| PublicKey::try_from(id).ok());
        let (Some(to), Some(direct)) = (to, links.iroh()) else {
            return;
        };
        // Sealing and addressing read the device, which the state no longer has.
        state.devices.retain(|d| d.identity != ending.identity);
        state.devices.push(Device {
            identity: ending.identity.clone(),
            kind: PairKind::Person,
            name: ending.name.clone(),
            card: ending.card.to_string(),
            prekey: ending.prekey.clone(),
            token: ending.token.to_string(),
            ..Device::default()
        });
        let (messages, _) = mpsc::unbounded_channel();
        let replier = Replier::new(state, direct, links.relay(), messages);
        let reply = Reply::Revoked {
            relation: ending.relation,
        };
        let pipe = false;
        let went = replier.deliver(Answer { to, pipe, reply }).await;
        // A removal ends the round. Nothing confirms a `revoked`, so one that went over a round that ended is
        // said again too; the new round had its look while this try held the claim: another one, now.
        if self.other_round(Some(&links)) {
            self.inner.waits.forget(&what);
            drop(claim);
            return self.inner.queue.back.notify_one();
        }
        if !went {
            return;
        }
        let _changes = self.inner.changes.lock().await;
        let Ok(mut state) = self.inner.store.load() else {
            return;
        };
        let mut told = state.ending.iter_mut();
        if let Some(told) = told.find(|e| e.relation == ending.relation) {
            told.token = Secret::default();
        }
        // Not saved, it is only sent once more.
        let _ = self.inner.store.save(&state);
    }
}

/// Takes from `state` what the own device `gone` had a part in; saved with its removal, either way.
pub(super) fn part_own(state: &mut State, gone: &str, platform: u64) -> Result<(), Error> {
    // A PC may have had the tokens of the people: they get new ones.
    if !mobile(platform) {
        rotation::rotate(state, state::now())?;
    }
    state.shared.retain(|s| s.from != gone);
    Ok(())
}

/// Keeps what is left of the relation with `device`. Over [`KEPT`] the oldest goes, told or not.
pub(super) fn keep_ending(state: &mut State, device: &Device, relation: Id16) {
    state.ending.push(ending(device, relation));
    let over = state.ending.len().saturating_sub(KEPT);
    state.ending.drain(..over);
}

/// Ends the relation with `before`, whose place a new one took on both sides: only the PCs may not know yet.
pub(crate) fn keep_replaced(state: &mut State, before: &Device) {
    if let Some(relation) = relations::id_of(&before.relation) {
        state.ended.push(relation);
        let token = String::new();
        let before = Device {
            token,
            ..before.clone()
        };
        keep_ending(state, &before, relation);
    }
}

/// What is kept of the relation with `device`; who already ended it is not told.
fn ending(device: &Device, relation: Id16) -> Ending {
    let now = state::now();
    let token = if device.ended_by_peer {
        String::new()
    } else {
        device.token.clone()
    };
    // 0 for a relation never shared: the PCs are told nothing.
    let counter = if device.sync_counter > 0 {
        relations::next(device.sync_counter, now)
    } else {
        0
    };
    Ending {
        relation,
        identity: device.identity.clone(),
        name: device.name.clone(),
        card: device.card.clone().into(),
        prekey: device.prekey.clone(),
        token: token.into(),
        counter,
        at: now,
        own: device.is_own(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A person whose counter is ahead of the clock: it was moved back.
    fn person(ended_by_peer: bool) -> Device {
        Device {
            kind: PairKind::Person,
            relation: hex::encode([1; 16]),
            sync_counter: state::now() + 1_000_000,
            ended_by_peer,
            ..Device::default()
        }
    }

    #[test]
    fn an_ending_is_above_everything_said_of_the_relation() {
        for ended_by_peer in [false, true] {
            let device = person(ended_by_peer);
            let ended = ending(&device, [1; 16]);
            assert_eq!(ended.counter, device.sync_counter + 1);
        }
    }

    #[test]
    fn pairing_again_keeps_the_end_of_the_old_relation() {
        let (mut state, before) = (State::default(), person(true));
        keep_replaced(&mut state, &before);
        assert_eq!(state.ended, [[1; 16]]);
        assert_eq!(state.ending[0].counter, before.sync_counter + 1);
        assert!(state.ending[0].token.is_empty());
    }
}
