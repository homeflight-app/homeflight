//! A pair made again with a device that is there. The last message of a pairing may be lost, and then only one
//! side keeps the new pair: so the one before goes on, and what comes with the new one's token is taken too.
//! Each side says something with it; whoever hears that puts the new pair in its place. The same goes for a
//! first pair that only the other side may have (`State::half`).

use std::collections::HashSet;

use hf_proto::common::PublicKey;
use tokio::sync::mpsc;

use super::cards::{decoded, own_card};
use crate::api::ending::keep_replaced;
use crate::api::{Core, Event, device_of};
use crate::control::Reply;
use crate::permissions;
use crate::replies::{Answer, Replier};
use crate::service::links::Wire;
use crate::service::queue::Claim;
use crate::service::rotation::keep_issued;
use crate::state::{self, Device, State, Store};

/// Puts the pair that waits with `identity` in the place of the one before; `false` when none does.
pub(crate) fn promote(state: &mut State, identity: &str) -> bool {
    let mut devices = state.devices.iter_mut();
    let Some(held) = devices.find(|d| d.identity == identity) else {
        let half = state.half.iter().position(|d| d.identity == identity);
        let Some(at) = half else { return false };
        let device = state.half.remove(at);
        add(state, device);
        return true;
    };
    let Some(next) = held.next.take() else {
        return false;
    };
    let mut before = std::mem::replace(held, *next);
    inherit(held, &mut before);
    if !before.is_own() {
        keep_replaced(state, &before);
    }
    true
}

/// Adds a pair with a device that was not there; a person gets a directory of their own.
pub(crate) fn add(state: &mut State, mut device: Device) {
    if !device.is_own() {
        let taken = permissions::dirs_of_others(state, &device.identity);
        device.inbox_dir = permissions::dir_name(&device.name, &device.identity, &taken);
    }
    state.devices.push(device);
}

/// What `device` keeps of the pair `before`, with the same one.
fn inherit(device: &mut Device, before: &mut Device) {
    if !device.is_own() {
        device.inbox_dir.clone_from(&before.inbox_dir);
        device.old_inbox_dirs = std::mem::take(&mut before.old_inbox_dirs);
    }
    // One they ended gives nothing.
    if !before.ended_by_peer {
        // What they sealed before they had this one.
        keep_issued(before, state::now());
        device.old_issued = std::mem::take(&mut before.old_issued);
        if !device.is_own() {
            // What was already given to them, or accepted, is not asked for again.
            device.accepted |= before.accepted;
            device.grant = device.grant.take().or(before.grant.take());
        }
    }
    // What the user called it outlives a new pairing, unless they typed a name for this one.
    if device.label.is_empty() {
        device.label = std::mem::take(&mut before.label);
    }
    device.last_used = before.last_used;
    // What was sealed until now is for the one before.
    device.paired = state::now();
    let seq = |device: &Device| decoded(&device.card).map(|card| card.unverified().seq);
    if seq(before) > seq(device) {
        device.card = std::mem::take(&mut before.card);
        device.prekey = std::mem::take(&mut before.prekey);
        // A person's is the one just said yes to.
        if device.is_own() {
            device.name = std::mem::take(&mut before.name);
        }
        device.platform = before.platform;
    }
}

impl Core {
    /// Something of `from` was tagged with `token`: when it is that of the pair that waits, they have it.
    pub(super) fn heard_next(&self, state: &State, from: &str, token: [u8; 16]) {
        if state.waits_for(from, token) {
            // Not awaited by the receive loop: the lock may be held by a send that waits for it.
            self.aside(self.clone().take_next(from.to_owned(), token));
        }
    }

    async fn take_next(self, from: String, token: [u8; 16]) {
        let changes = self.inner.changes.lock().await;
        let Ok(mut state) = self.inner.store.load() else {
            return;
        };
        // Paired once more meanwhile, it is another.
        if !state.waits_for(&from, token)
            || !promote(&mut state, &from)
            || self.inner.store.save(&state).is_err()
        {
            return;
        }
        drop(changes);
        // They wait for an answer to the token of before, which the other side may not know.
        for send in self.waiting() {
            if device_of(&send.peer) == from {
                self.halt(&send.id).await;
            }
        }
        self.inner.changed.send_replace(());
        self.inner.options.events.on_event(Event::Destinations);
        // The other side may wait for the same. Lost, it goes on asking.
        let card =
            |state: &State| own_card(state).map(|(n, card)| (n, Reply::Card(Box::new(card))));
        let _ = self.say(&from, card).await;
        self.inner.queue.back.notify_one();
    }

    /// Says something with the pairs that wait to those of `peers`, just heard, or all: this device's card,
    /// which every version takes and `ack`s.
    pub(crate) async fn tell_pending(&self, peers: Option<&HashSet<String>>) {
        let Ok(state) = self.inner.store.load() else {
            return;
        };
        let now = state::now();
        let mut sends = self.inner.sends.lock().await;
        for next in state.waiting_pairs() {
            let what = format!("pair {}", next.relation);
            if peers.is_none_or(|peers| peers.contains(&next.identity))
                && let Some(claim) = self.claim(&what)
                && self.inner.waits.take(&what, peers.is_some(), now)
            {
                sends.spawn(self.clone().tell_next(claim, next.identity.clone(), what));
            }
        }
    }

    /// One try.
    async fn tell_next(self, _claim: Claim, to: String, what: String) {
        let Ok(links) = Wire::Service(self.inner.links.subscribe()).links().await else {
            return self.inner.waits.forget(&what);
        };
        let Ok(mut state) = self.inner.store.load() else {
            return;
        };
        let peer = hex::decode(&to).ok();
        let peer = peer.and_then(|id| PublicKey::try_from(id).ok());
        // Only here: what is sealed and addressed reads the device.
        let next = promote(&mut state, &to);
        let card = own_card(&state).filter(|_| next);
        let (Some(to), Some(direct), Some((_, card))) = (peer, links.iroh(), card) else {
            return;
        };
        let (messages, _) = mpsc::unbounded_channel();
        let replier = Replier::new(state, direct, links.relay(), messages);
        let reply = Reply::Card(Box::new(card));
        let pipe = false;
        if !replier.deliver(Answer { to, pipe, reply }).await && self.other_round(Some(&links)) {
            self.inner.waits.forget(&what);
        }
    }
}
