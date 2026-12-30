//! Delivering what is held (wire.md §5.2 rules 3 to 5): each complete hold is pushed to its target,
//! exactly as stored, until an `ack`, the signer's `cancel` or its time deletes it. An error, or a refusal,
//! only leaves it for the next look.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use hf_proto::common::Id16;
use hf_proto::identity::card::SignedCard;

use super::person_holds::{self, Standing};
use super::store;
use crate::api::Core;
use crate::error::Error;
use crate::outgoing::HELD_DIR;
use crate::peer::Peer;
use crate::service::queue::Claim;
use crate::state::{self, Store};

/// The first wait before a hold is tried again on a target that is there; it doubles up to the last.
const AGAIN: Duration = Duration::from_secs(2);
const AGAIN_MAX: Duration = Duration::from_secs(16);

/// How often the relay is asked for the targets of the complete holds, however long the queue waits.
const HOLD_LOOK: Duration = Duration::from_secs(30);

/// The most holds pushed at once.
const TURNS: usize = 3;

/// The turns to push a hold.
pub(crate) struct Turns(tokio::sync::Semaphore);

impl Default for Turns {
    fn default() -> Self {
        Turns(tokio::sync::Semaphore::new(TURNS))
    }
}

/// How a try at a hold ended.
enum Tried {
    /// Delivered, or there is nothing to deliver any more.
    Over,
    /// Not by now; the target, when another try soon may do.
    Failed(Option<Box<Peer>>),
}

impl Core {
    /// Spawns one try at each complete hold: those for `peers`, or all.
    pub(crate) async fn deliver_holds(&self, peers: Option<&HashSet<String>>) {
        let entries = store::entries(self);
        if !entries.is_empty()
            && let Ok(state) = self.inner.store.load()
        {
            person_holds::prune(self, &state);
        }
        for (_, id) in entries {
            let Some(transfer) = id else { continue };
            let name = format!("hold {}", hex::encode(transfer));
            let Some(claim) = self.claim(&name) else {
                // Its target is back while it is tried: it may go at once.
                let hold = peers.and_then(|_| store::load(self, transfer));
                let target = hold.map(|(hold, _)| hex::encode(hold.target.unverified().identity));
                if target.is_some_and(|target| peers.is_some_and(|p| p.contains(&target))) {
                    self.inner.queue.missed().insert(name);
                }
                continue;
            };
            // One that does not read may be being written: only `expire` deletes it.
            let Some((hold, spool)) = store::load(self, transfer) else {
                continue;
            };
            if store::due(&hold, &spool, state::now()) {
                let _ = spool.remove();
                continue;
            }
            let target = hex::encode(hold.target.unverified().identity);
            let complete = spool.len() as u64 + 1 == hold.objects;
            if !complete || peers.is_some_and(|peers| !peers.contains(&target)) {
                continue;
            }
            let core = self.clone();
            let task = async move {
                core.insist(&claim, transfer).await;
            };
            let mut sends = self.inner.sends.lock().await;
            sends.spawn(Box::pin(task));
        }
    }

    fn held(&self, transfer: Id16) -> PathBuf {
        let home = &self.inner.options.home;
        home.join(HELD_DIR).join(hex::encode(transfer))
    }

    /// Tries the hold of `transfer`, and again soon while its target is there.
    async fn insist(&self, claim: &Claim, transfer: Id16) {
        let mut wait = AGAIN;
        while let Tried::Failed(Some(peer)) = self.deliver(transfer).await {
            let came = self.inner.queue.missed().remove(claim.id());
            let Ok(state) = self.inner.store.load() else {
                return;
            };
            if wait > AGAIN_MAX || !(came || self.shows(&state, &peer).await) {
                return;
            }
            tokio::time::sleep(wait).await;
            wait *= 2;
        }
    }

    /// Ends never: every [`HOLD_LOOK`], tries the complete holds whose target the relay says is there.
    pub(crate) async fn watch_holds(&self) {
        loop {
            tokio::time::sleep(HOLD_LOOK).await;
            let mut there = HashSet::new();
            let mut asked = HashSet::new();
            for (_, id) in store::entries(self) {
                let Some((hold, spool)) = id.and_then(|id| store::load(self, id)) else {
                    continue;
                };
                let target = hex::encode(hold.target.unverified().identity);
                let whole = spool.len() as u64 + 1 == hold.objects;
                if !whole || !asked.insert(target.clone()) {
                    continue;
                }
                let state = self.inner.store.load();
                let peer = Peer::of_card(&hold.target, hold.send_token, state::now());
                if let (Ok(state), Ok(peer)) = (state, peer)
                    && self.shows(&state, &peer).await
                {
                    there.insert(target);
                }
            }
            if !there.is_empty() {
                self.deliver_holds(Some(&there)).await;
            }
            self.watch_owed().await;
        }
    }

    /// One try at the hold of `transfer`; it is deleted when the target's `ack` comes.
    async fn deliver(&self, transfer: Id16) -> Tried {
        let _turn = self.inner.queue.holds.0.acquire().await;
        // Read now: it may have been deleted while it waited.
        let Some((hold, mut spool)) = store::load(self, transfer) else {
            return Tried::Over;
        };
        let Ok(own) = self.inner.store.load() else {
            return Tried::Failed(None);
        };
        let now = state::now();
        let mut card = hold.target.clone();
        let mut token = hold.send_token;
        let person = store::for_person(&self.held(transfer));
        if person_holds::dropped(self, &own, transfer, person) {
            return Tried::Over;
        }
        if person {
            // Looked at before each try: the relation may have ended.
            let target = hold.target.unverified().identity;
            match person_holds::standing(&own, &hold.sender, &target, now) {
                Standing::Live if self.inner.sharing.is_open() => {}
                _ => return Tried::Failed(None),
            }
            // This PC's own card of the phone: the person may hold an old one.
            let phone = own.own_device(&hex::encode(target));
            let stored = phone.and_then(|d| hex::decode(&d.card).ok());
            let Some(stored) = stored.and_then(|b| SignedCard::decode(&b).ok()) else {
                return Tried::Failed(None);
            };
            card = stored;
            token = person_holds::token_now(&own, &hold.sender, &target).unwrap_or(token);
        }
        let Ok(peer) = Peer::of_card(&card, token, now) else {
            return Tried::Failed(None);
        };
        spool.in_order();
        let pushed = self.push_held(&own, &peer, transfer, &mut spool).await;
        // Where every object went, only the `ack` is missing, and it was asked for.
        let cut = spool.delivered() <= spool.len() as u64;
        match pushed {
            Ok(()) => {
                let _ = spool.remove();
                Tried::Over
            }
            Err(Error::Iroh(_) | Error::Relay(_)) if cut => Tried::Failed(Some(Box::new(peer))),
            Err(_) => Tried::Failed(None),
        }
    }
}
