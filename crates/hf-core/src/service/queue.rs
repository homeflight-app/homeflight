//! The sender's queue: every listed send that has not ended is pushed again until it arrives or its
//! envelope expires.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::Poll;
use std::time::{Duration, Instant};

use futures_util::future::join_all;
use hf_delivery::{Block, FailReason, SendState, WaitReason};
use hf_proto::common::{Id16, PublicKey};
use tokio::sync::{Notify, OwnedSemaphorePermit};
use tokio::task::AbortHandle;

use crate::api::{Core, Direction, device_of};
use crate::error::Error;
use crate::history::{Record, finished};
use crate::outgoing::{self, Spool};
use crate::service::set_state;
use crate::state::{self, Home, State, Store};

mod again;
mod claim;
mod ends;
mod full;
pub(crate) mod given;
pub(crate) mod knobs;
mod still;
mod ways;

pub(crate) use claim::{Claim, tid};
pub(crate) use full::TOLD;
pub(crate) use knobs::ack_wait;
use knobs::{first_wait, stall_limit, still_limit, unstalled};
use still::Still;

/// The longest wait.
const WAIT_MAX: Duration = Duration::from_mins(5);

/// What the queue keeps in memory.
#[derive(Default)]
pub(crate) struct Queue {
    /// The sends being sealed or pushed, by id, with the task that pushes each.
    active: Mutex<HashMap<String, Option<AbortHandle>>>,
    /// Those of `active` whose device something came from while they were worked on.
    missed: Mutex<HashSet<String>>,
    /// Those told as waiting while their push goes on.
    still: Mutex<HashSet<String>>,
    /// Starts the waits over: a send is new, or one arrived.
    changed: Notify,
    /// Notified when the relay connection is up, the first time or again.
    pub(crate) back: Arc<Notify>,
    /// The devices something came from since the last look, by identity, and the sends to try once more, by id.
    peers: Mutex<HashSet<String>>,
    heard: Notify,
    /// The turns to push a hold, apart from those of this device's sends.
    pub(crate) holds: crate::guardian::Turns,
    /// The turn to wake a phone: two sends to one share the wake.
    pub(crate) wakes: tokio::sync::Mutex<()>,
    /// The server mailboxes.
    pub(crate) mail: crate::mailbox_route::Mail,
    /// Until when each guardian is not asked again for a target, after it declined.
    refused: Mutex<HashMap<(String, String), u64>>,
    /// Which own guardians know which own devices.
    pub(crate) knows: crate::guardian::knows::Knows,
    /// The sends being handed to a guardian now: the system does not take one from it.
    handing: Mutex<HashSet<Id16>>,
    /// How many times each guardian took all of a send and said nothing.
    silent: Mutex<HashMap<(String, Id16), u8>>,
    /// What each guardian took of each send, and the `ack`s they are owed.
    pub(crate) given: given::Given,
    /// Who does not know yet that a send is withdrawn.
    withdrawn: ends::Withdrawn,
}

impl Queue {
    pub(crate) fn wake(&self) {
        self.changed.notify_one();
    }

    /// Something came from the device `peer`: what waits for it goes now.
    pub(crate) fn heard(&self, peer: &PublicKey) {
        let mut peers = self.peers.lock().unwrap_or_else(PoisonError::into_inner);
        peers.insert(hex::encode(peer));
        self.heard.notify_one();
    }

    /// [`Queue::heard`] of an identity in hex.
    pub(crate) fn heard_hex(&self, peer: &str) {
        let mut identity = [0; 32];
        if hex::decode_to_slice(peer, &mut identity).is_ok() {
            self.heard(&identity);
        }
    }

    /// Tries the send `id` once more, and no other to its device: two of them would call each other for ever.
    fn once_more(&self, id: String) {
        let mut peers = self.peers.lock().unwrap_or_else(PoisonError::into_inner);
        peers.insert(id);
        self.heard.notify_one();
    }

    pub(crate) fn handing(&self) -> MutexGuard<'_, HashSet<Id16>> {
        self.handing.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Leaves `guardian` alone about `target` until the time `until`.
    pub(crate) fn refuse(&self, guardian: &str, target: &str, until: u64) {
        let mut refused = self.refused.lock().unwrap_or_else(PoisonError::into_inner);
        refused.insert((guardian.to_owned(), target.to_owned()), until);
    }

    pub(crate) fn refused(&self, guardian: &str, target: &str, now: u64) -> bool {
        let refused = self.refused.lock().unwrap_or_else(PoisonError::into_inner);
        let until = refused.get(&(guardian.to_owned(), target.to_owned()));
        until.is_some_and(|until| now < *until)
    }

    /// The count of `guardian`'s silences about the send `id`, after `more`.
    pub(crate) fn silences(&self, guardian: &str, id: Id16, more: u8) -> u8 {
        let mut silent = self.silent.lock().unwrap_or_else(PoisonError::into_inner);
        let count = silent.entry((guardian.to_owned(), id)).or_default();
        *count = count.saturating_add(more);
        *count
    }

    /// Forgets the silences about the send `id`, which ended.
    fn spoken(&self, id: Id16) {
        let mut silent = self.silent.lock().unwrap_or_else(PoisonError::into_inner);
        silent.retain(|(_, of), _| *of != id);
        self.given.forget(id);
    }

    pub(crate) fn missed(&self) -> MutexGuard<'_, HashSet<String>> {
        self.missed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The sends told as waiting whose push goes on: no watch is for them.
    pub(crate) fn still(&self) -> MutexGuard<'_, HashSet<String>> {
        self.still.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn take_heard(&self) -> HashSet<String> {
        std::mem::take(&mut self.peers.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn active(&self) -> MutexGuard<'_, HashMap<String, Option<AbortHandle>>> {
        self.active.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Core {
    /// Ends the push of the send `id`, if one runs, and waits for it to be gone.
    pub(crate) async fn halt(&self, id: &str) {
        let task = self.inner.queue.active().get(id).cloned().flatten();
        let Some(task) = task else { return };
        task.abort();
        while !task.is_finished() {
            tokio::task::yield_now().await;
        }
    }

    /// The listed sends that have not ended.
    pub(crate) fn waiting(&self) -> Vec<Record> {
        let mut records = self.history().list(state::now());
        records.retain(|r| r.direction == Direction::Sent && !finished(&r.state));
        records
    }

    /// Looks at the queue now and then, for as long as the service runs.
    pub(crate) async fn keep_sending(self) {
        let first = first_wait();
        let mut wait = first;
        self.look(None).await;
        let queue = &self.inner.queue;
        let mut holds = Box::pin(self.watch_holds());
        loop {
            // Frees the tasks that ended. The lock is not waited for: `holds`, not polled here, may be next for it.
            while (self.inner.sends.try_lock()).is_ok_and(|mut s| s.try_join_next().is_some()) {}
            // Also as soon as a phone may be rung again.
            let next = self.next_ring(None).map_or(wait, |ring| wait.min(ring));
            tokio::select! {
                () = &mut holds => {}
                () = tokio::time::sleep(next) => {
                    self.look(None).await;
                    wait = (wait * 2).min(WAIT_MAX.max(first));
                }
                () = queue.changed.notified() => wait = first,
                () = queue.back.notified() => {
                    wait = first;
                    self.greet(false).await;
                    self.look(None).await;
                }
                () = queue.heard.notified() => {
                    wait = first;
                    self.look(Some(&queue.take_heard())).await;
                }
            }
        }
    }

    /// Drops the expired sends and pushes the others that are due: those to `peers`, or all.
    async fn look(&self, peers: Option<&HashSet<String>>) {
        let now = state::now();
        // Oldest first, so that they take their turns in order.
        for record in self.waiting().into_iter().rev() {
            let heard = peers.is_some_and(|peers| peers.contains(device_of(&record.peer)));
            if !heard && peers.is_some_and(|peers| !peers.contains(&record.id)) {
                continue;
            }
            let Some(claim) = self.claim(&record.id) else {
                if heard {
                    self.inner.queue.missed().insert(record.id);
                }
                continue;
            };
            if record.outbox.is_some_and(|o| now >= o.expires) {
                self.expire(claim.id(), now);
            } else {
                self.push(claim).await;
            }
        }
        self.forget_full(now);
        self.tell_withdrawn(peers);
        outgoing::prune(&home(self), now);
        self.tell_folders(peers).await;
        self.tell_cards(peers).await;
        self.tell_ended().await;
        if let Some(peers) = peers {
            self.release_owed(peers);
        }
        self.deliver_holds(peers).await;
    }

    /// Spawns one try at the claimed send, which waits for its turn.
    pub(crate) async fn push(&self, claim: Claim) {
        self.push_after(claim, Vec::new()).await;
    }

    /// [`Core::push`] once the tries in `told` are over, or [`TOLD`] went by.
    pub(crate) async fn push_after(&self, claim: Claim, told: Vec<ends::Told>) {
        // Polled here so that the sends queue for a turn in the order they were asked for.
        let mut turn = Box::pin(Arc::clone(&self.inner.slots).acquire_owned());
        let first = futures_util::poll!(turn.as_mut());
        let core = self.clone();
        let id = claim.id.clone();
        let task = async move {
            let _ = tokio::time::timeout(TOLD, join_all(told)).await;
            let turn = match first {
                Poll::Ready(turn) => turn,
                Poll::Pending => turn.await,
            };
            core.attempt(claim, turn.ok()).await;
        };
        let mut sends = self.inner.sends.lock().await;
        while sends.try_join_next().is_some() {}
        let task = sends.spawn(Box::pin(task));
        if let Some(slot) = self.inner.queue.active().get_mut(&id) {
            *slot = Some(task);
        }
    }

    async fn attempt(&self, claim: Claim, _turn: Option<OwnedSemaphorePermit>) {
        let Ok(id) = self.own(claim.id()) else { return };
        knobs::tried(claim.id());
        let Some(record) = self.waiting().into_iter().find(|r| r.id == claim.id) else {
            // Cancelled while it was sealed or waited for its turn.
            return self.forget(id);
        };
        let now = state::now();
        if record.outbox.as_ref().is_some_and(|o| now >= o.expires) {
            return self.expire(&claim.id, now);
        }
        let mut spool = match Spool::open(&home(self), id) {
            Ok(spool) => spool,
            Err(error) => return self.cannot_try(id, &error).await,
        };
        let found = self.inner.store.load().and_then(|state| {
            let peer = self.peer_of(&state, &record.peer, id, &mut spool)?;
            Ok((state, peer))
        });
        let (state, peer) = match found {
            Ok(found) => found,
            Err(error) => return self.cannot_try(id, &error).await,
        };
        // The relay's limit for today: until it resets, only the direct path is tried.
        let resting = match record.state {
            SendState::Waiting(WaitReason::QuotaToday(resets)) => {
                // Another day pays again for what goes again: the receiver asks for what it lacks.
                spool.overlap = 0;
                (now < resets).then_some(resets)
            }
            _ => None,
        };
        let core = self.clone();
        let moved = spool.moved().subscribe();
        let still = Still::default();
        let told = still.clone();
        spool.on_state(move |to| {
            told.said(&to);
            set_state(&core, id, to);
        });
        let left = moved.clone();
        let mut rest = None;
        let phone = hex::encode(peer.prekey.identity);
        let ring = self
            .next_ring(Some(&phone))
            .map(|left| Instant::now() + left);
        let push = self.try_push(&state, &peer, id, &mut spool, resting.is_some(), &mut rest);
        let pushed = unstalled(Box::pin(push), moved, stall_limit());
        let pushed = self
            .told_still(id, pushed, still, left, still_limit())
            .await;
        let pushed = pushed.unwrap_or_else(|| Err(Error::Iroh("no progress".into())));
        // Its phone answered while it was pushed, perhaps for another send only, or could be rung again: the
        // look of that moment passed over this send.
        let due = ring.is_some_and(|at| at <= Instant::now());
        let again = rest.is_some() && (self.inner.queue.missed().remove(&claim.id) || due);
        self.settle(&state, &pushed, spool, id, resting, rest);
        let own = claim.id.clone();
        drop(claim);
        if again {
            self.inner.queue.once_more(own);
        }
    }

    /// What a push leaves of the send: ended, or waiting for the next try.
    fn settle(
        &self,
        state: &State,
        pushed: &Result<(), Error>,
        spool: Spool,
        id: Id16,
        resting: Option<u64>,
        rest: Option<SendState>,
    ) {
        let holder = self.holder(state, id);
        let ended = match pushed {
            Ok(()) => {
                self.inner.queue.wake();
                if let Some(manifest_hash) = spool.manifest_hash() {
                    self.release(id, holder.map(|(guardian, _)| guardian), manifest_hash);
                }
                self.inner.queue.spoken(id);
                SendState::Delivered(state::now())
            }
            // The receiver's reason 3: no space.
            Err(Error::Declined(3)) => {
                let ended = SendState::Failed(FailReason::NoSpace, state::now());
                if spool.is_half_there() {
                    // It asks for the rest once it has room.
                    return spool.tell(ended);
                }
                ended
            }
            Err(Error::Declined(_)) => SendState::Declined(state::now()),
            Err(Error::Blocked(Block::UpdateNeeded)) => {
                SendState::Failed(FailReason::Other, state::now())
            }
            Err(Error::QuotaToday { resets, .. }) => {
                return spool.tell(SendState::Waiting(WaitReason::QuotaToday(*resets)));
            }
            // The direct try of a resting send found nobody, or was cut: it goes on resting.
            Err(Error::Iroh(_) | Error::Relay(_) | Error::Io(_) | Error::Json(_))
                if let Some(resets) = resting =>
            {
                if spool.delivered() <= spool.len() as u64 {
                    spool.tell(SendState::Waiting(WaitReason::QuotaToday(resets)));
                }
                return;
            }
            Err(Error::Iroh(_) | Error::Relay(_) | Error::Io(_) | Error::Json(_))
                if let Some((_, name)) = &holder =>
            {
                return spool.tell(SendState::HeldBy(name.clone()));
            }
            // Every object went and only the `ack` is missing: it stays as it says.
            Err(_) if spool.delivered() > spool.len() as u64 => return,
            Err(Error::Iroh(_) | Error::Relay(_) | Error::Io(_) | Error::Json(_))
                if let Some(rest) = rest =>
            {
                return spool.tell(rest);
            }
            Err(Error::Iroh(_) | Error::Relay(_) | Error::Io(_) | Error::Json(_)) => {
                return spool.tell(SendState::Waiting(WaitReason::DeviceOn));
            }
            Err(_) => return self.give_up(id),
        };
        spool.tell(ended);
        let _ = spool.remove();
    }
}

fn home(core: &Core) -> Home {
    Home {
        dir: core.inner.options.home.clone(),
        store: core.inner.store.clone(),
    }
}
