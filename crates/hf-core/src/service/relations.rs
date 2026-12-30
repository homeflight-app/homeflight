//! The phone tells its own PCs about its relations with people until each acknowledged, and the PC keeps
//! what it is told and answers `ack`.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard, PoisonError};

use hf_proto::common::{Hash32, Id16, PublicKey};
use tokio::sync::mpsc;

use crate::api::Core;
use crate::control::Reply;
use crate::guardian::{person_holds, persons};
use crate::push::registration::mobile;
use crate::relations::{self, Merge};
use crate::replies::{Answer, Replier};
use crate::service::links::Wire;
use crate::service::queue::Claim;
use crate::service::queue::knobs::first_wait;
use crate::state::{self, Device, Ending, SharedGrant, SharedRelation, State, Store};

mod confirmed;

pub(crate) use confirmed::{Receipt, What, ack};

/// An acknowledged relation is sent again this long after, so that a restored PC catches up.
const AGAIN: u64 = 24 * 3600;

/// The longest wait for an `ack` before sending again.
const WAIT_MAX: u64 = 3600;

/// The shortest wait when the PC was just heard from.
const WAIT_HEARD: u64 = 60;

/// How long a removed person's card is kept when no PC needs it.
const KEPT_FOR: u64 = 24 * 3600;

/// The newest send of each relation to each PC, in memory only.
#[derive(Default)]
pub(crate) struct Told(Mutex<HashMap<(String, Id16), Sent>>);

struct Sent {
    counter: u64,
    /// The envelope and manifest hash an `ack` must name; `None` once it came.
    envelope: Option<(Id16, Hash32)>,
    at: u64,
    wait: u64,
    /// How many sends of `counter` were taken; only `confirmed.rs` counts them.
    tries: u8,
}

impl Told {
    fn lock(&self) -> MutexGuard<'_, HashMap<(String, Id16), Sent>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn clear(&self) {
        self.lock().clear();
    }

    /// Whether to send `counter` now to the PC that acknowledged `synced`.
    fn due(&self, key: &(String, Id16), counter: u64, synced: u64, heard: bool, now: u64) -> bool {
        let told = self.lock();
        let Some(sent) = told.get(key).filter(|s| s.counter == counter) else {
            return true;
        };
        let since = now.saturating_sub(sent.at);
        // Only the state says it was acknowledged: a PC paired again starts over.
        if synced >= counter {
            return since >= AGAIN;
        }
        since >= sent.wait || (heard && since >= WAIT_HEARD)
    }

    /// Notes a send, replacing the one before.
    pub(crate) fn sent(
        &self,
        key: (String, Id16),
        counter: u64,
        envelope: (Id16, Hash32),
        now: u64,
    ) {
        let mut told = self.lock();
        let before = told.get(&key);
        let wait = before
            .filter(|s| s.counter == counter && s.envelope.is_some())
            .map_or(first_wait().as_secs(), |s| (s.wait * 2).min(WAIT_MAX));
        let tries = before
            .filter(|s| s.counter == counter)
            .map_or(0, |s| s.tries);
        let envelope = Some(envelope);
        let at = now;
        told.insert(
            key,
            Sent {
                counter,
                envelope,
                at,
                wait,
                tries,
            },
        );
    }

    /// Forgets a send nobody took, so that it goes at the next look; the growing wait is for a PC that
    /// takes and does not acknowledge.
    fn unsent(&self, key: &(String, Id16), envelope: (Id16, Hash32)) {
        let mut told = self.lock();
        if told.get(key).is_some_and(|s| s.envelope == Some(envelope)) {
            told.remove(key);
        }
    }

    /// The relation and counter the `ack` of `pc` is for; only that PC's own send is consumed.
    fn acked(&self, pc: &str, envelope: (Id16, Hash32)) -> Option<(Id16, u64)> {
        let mut told = self.lock();
        let mut theirs = told.iter_mut();
        let ((_, relation), sent) =
            theirs.find(|((to, _), s)| to == pc && s.envelope == Some(envelope))?;
        sent.envelope = None;
        Some((*relation, sent.counter))
    }
}

/// The own PCs.
fn pcs(state: &State) -> impl Iterator<Item = &Device> {
    state.own_devices().filter(|d| !mobile(d.platform))
}

/// The relation as it is now: the person's, or what is left of one the user ended.
fn current(state: &State, relation: Id16) -> Option<SharedRelation> {
    let hex = hex::encode(relation);
    let person = state.devices.iter();
    let person = person.filter(|d| !d.is_own()).find(|d| d.relation == hex);
    match person {
        Some(person) => Some(of_person(state, person, relation)),
        None => state
            .ending
            .iter()
            .find(|e| e.relation == relation)
            .map(of_ending),
    }
    .filter(|s| s.counter > 0)
}

fn of_person(state: &State, person: &Device, relation: Id16) -> SharedRelation {
    let folder = person.grant.as_ref().and_then(|g| g.folder);
    let grant = folder.and_then(|folder| {
        let id = hex::encode(folder);
        let label = state.folders.iter().find(|f| f.id == id)?.label.clone();
        Some(SharedGrant { folder, label })
    });
    SharedRelation {
        from: String::new(),
        relation,
        card: person.card.clone().into(),
        token_to_peer: person.token.clone().into(),
        token_from_peer: person.issued.clone().into(),
        grant,
        active: !person.ended_by_peer,
        counter: person.sync_counter,
        accepted: person.accepted && !person.ended_by_peer,
        heard: 0,
    }
}

fn of_ending(ending: &Ending) -> SharedRelation {
    SharedRelation {
        relation: ending.relation,
        card: ending.card.clone(),
        counter: ending.counter,
        ..SharedRelation::default()
    }
}

/// Every relation that was ever shared.
fn all(state: &State) -> Vec<Id16> {
    let people = state.devices.iter().filter(|d| !d.is_own());
    let people = people.filter_map(|d| relations::id_of(&d.relation));
    people
        .chain(state.ending.iter().map(|e| e.relation))
        .collect()
}

/// Whether nothing needs `ending` any more.
fn over(state: &State, ending: &Ending, now: u64) -> bool {
    if !ending.token.is_empty() {
        return false;
    }
    // The PCs are told nothing of an own device.
    if ending.own {
        return true;
    }
    if pcs(state).next().is_none() {
        return now >= ending.at.saturating_add(KEPT_FOR);
    }
    let relation = hex::encode(ending.relation);
    // A PC paired after the end is told too, but not waited for.
    ending.counter == 0
        || pcs(state)
            .filter(|d| d.paired <= ending.at)
            .all(|d| d.synced.get(&relation).copied() >= Some(ending.counter))
}

/// Numbers the relations from before they were shared, drops the `revoked` token nobody took in
/// time and the endings that are over. Returns whether the state changed.
fn tidy(state: &mut State, now: u64) -> bool {
    let mut saved = relations::age(state, now);
    for device in &mut state.devices {
        // One they ended before that was never shared.
        if !device.is_own() && !device.ended_by_peer && device.sync_counter == 0 {
            relations::changed(device);
            saved = true;
        }
    }
    for ending in &mut state.ending {
        if !ending.token.is_empty() && now >= ending.told_until() {
            ending.token = state::Secret::default();
            saved = true;
        }
    }
    let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut state.ending)
        .into_iter()
        .partition(|e| over(state, e, now));
    state.ending = kept;
    for ending in &gone {
        let relation = hex::encode(ending.relation);
        for device in &mut state.devices {
            device.synced.remove(&relation);
        }
    }
    saved || !gone.is_empty()
}

impl Core {
    /// Sends each own PC what is due of each relation; `peers` were just heard from.
    pub(crate) async fn tell_relations(&self, peers: Option<&HashSet<String>>) {
        let now = state::now();
        // The receive loop runs this, and must not wait for the lock (receive/heard.rs): tidy next time.
        let changes = self.inner.changes.try_lock();
        let Ok(mut state) = self.inner.store.load() else {
            return;
        };
        if changes.is_ok() && tidy(&mut state, now) && self.inner.store.save(&state).is_err() {
            return;
        }
        drop(changes);
        let mut sends = self.inner.sends.lock().await;
        for relation in all(&state) {
            let Some(shared) = current(&state, relation) else {
                continue;
            };
            let hex = hex::encode(relation);
            for pc in pcs(&state) {
                let key = (pc.identity.clone(), relation);
                let synced = pc.synced.get(&hex).copied().unwrap_or(0);
                let heard = peers.is_some_and(|p| p.contains(&pc.identity));
                let told = &self.inner.relations;
                if told.due(&key, shared.counter, synced, heard, now)
                    && let Some(claim) = self.claim(&format!("rel {} {hex}", pc.identity))
                {
                    sends.spawn(self.clone().tell_relation(claim, key.0, relation));
                }
            }
        }
    }

    /// One try.
    async fn tell_relation(self, _claim: Claim, pc: String, relation: Id16) {
        let Ok(links) = Wire::Service(self.inner.links.subscribe()).links().await else {
            return;
        };
        // Read now, so that a person removed meanwhile goes as ended. An end saved while this send is
        // under way has a higher counter and is final: the PC's merge covers that.
        let Ok(state) = self.inner.store.load() else {
            return;
        };
        let Some(shared) = current(&state, relation) else {
            return;
        };
        let to = hex::decode(&pc).ok();
        let to = to.and_then(|id| PublicKey::try_from(id).ok());
        let (Some(to), Some(direct)) = (to, links.iroh()) else {
            return;
        };
        let (messages, _) = mpsc::unbounded_channel();
        let replier = Replier::new(state, direct, links.relay(), messages);
        let counter = shared.counter;
        let reply = Reply::RelationSync {
            shared: Box::new(shared),
            envelope: Id16::default(),
            hash: Hash32::default(),
        };
        let answer = Answer {
            to,
            pipe: false,
            reply,
        };
        // Noted before it leaves: the `ack` may be back before the send returns.
        let key = (pc, relation);
        let told = &self.inner.relations;
        let mut noted = None;
        let note = |envelope, hash| {
            noted = Some((envelope, hash));
            told.sent(key.clone(), counter, (envelope, hash), state::now());
        };
        if !replier.deliver_noting(answer, note).await
            && let Some(envelope) = noted
        {
            told.unsent(&key, envelope);
        }
    }

    /// Whether `reply` is a PC's `ack` of a relation; if so, keeps the counter that was sent.
    pub(crate) fn relation_acked(&self, from: &PublicKey, reply: &Reply) -> bool {
        let Reply::Ack {
            transfer,
            manifest_hash,
        } = reply
        else {
            return false;
        };
        let pc = hex::encode(from);
        let envelope = (*transfer, *manifest_hash);
        let Some((relation, counter)) = self.inner.relations.acked(&pc, envelope) else {
            return false;
        };
        // Not awaited by the receive loop: the lock may be held by a send that waits for it.
        self.aside(self.clone().keep_synced(pc, relation, counter));
        true
    }

    async fn keep_synced(self, pc: String, relation: Id16, counter: u64) {
        let _changes = self.inner.changes.lock().await;
        let Ok(mut state) = self.inner.store.load() else {
            return;
        };
        let Some(device) = state.devices.iter_mut().find(|d| d.identity == pc) else {
            return;
        };
        device.synced.insert(hex::encode(relation), counter);
        // Not saved, it is only sent once more.
        let _ = self.inner.store.save(&state);
        // An ending may be over now.
        self.inner.queue.wake();
    }

    /// Keeps what an own device shares, and answers `ack` once it is saved.
    pub(crate) async fn take_relation(
        self,
        shared: SharedRelation,
        answer: Answer,
        replier: Replier,
    ) {
        let changes = self.inner.changes.lock().await;
        let Ok(mut state) = self.inner.store.load() else {
            return;
        };
        let before = persons::cards(&state);
        let (from, relation) = (shared.from.clone(), shared.relation);
        // The sender is checked in here, against its removal meanwhile.
        let merged = relations::merge(&mut state, shared);
        match merged {
            Merge::Saved | Merge::Held => {}
            Merge::Full => return replier.note("a shared relation was not kept: limit reached"),
            Merge::Dropped => return,
        }
        let now = state::now();
        let mut held = state.shared.iter_mut();
        let held = held.find(|s| s.from == from && s.relation == relation);
        // Heard again; an hour's worth of repeats is not written.
        let again = held.filter(|s| merged == Merge::Saved || now >= s.heard.saturating_add(3600));
        let heard = again.map(|s| s.heard = now).is_some();
        if heard || merged == Merge::Saved {
            if self.inner.store.save(&state).is_err() {
                return;
            }
            self.inner.sharing.nudge.notify_one();
            // With an ended relation go the holds it was for.
            person_holds::prune(&self, &state);
        }
        drop(changes);
        drop(replier.post(vec![answer]));
        if persons::cards(&state) != before {
            // The next round takes their connections.
            self.inner.changed.send_replace(());
        }
    }

    /// Forgets what was sent to a removed PC, or what a removed phone had shared.
    pub(crate) fn forget_told(&self, pc: &str) {
        self.inner.sharing.nudge.notify_one();
        self.inner.relations.lock().retain(|(to, _), _| to != pc);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
