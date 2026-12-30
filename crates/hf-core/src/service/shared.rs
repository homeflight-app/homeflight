//! A desktop registers at its own relay the send tokens its owner's phone gave people (wire.md §3.5
//! rules 4 and 7), so that their queries reach it while the phone sleeps. Nothing else is done with
//! them here: a shared relation is no destination, and nothing is taken from the person.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use hf_identity::{STARTUP_COMPARE, TokenPolicy};
use hf_proto::common::Hash32;
use hf_proto::identity::card::SignedCard;
use hf_transport_relay::{ConnectionState, RelayClient, token_hash};
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use crate::api::Core;
use crate::guardian::person_holds::Daily;
use crate::push::registration::mobile;
use crate::service::queue::knobs::compare_wait;
use crate::state::{self, State, Store};

/// How often a waiting gate is looked at.
const TICK: Duration = Duration::from_secs(1);

/// How often the state is looked at once open: a card that names another relay nudges nobody.
const LOOK: Duration = Duration::from_mins(1);

/// What one run of the service knows of the shared relations.
#[derive(Default)]
pub(crate) struct Sharing {
    gate: Mutex<Gate>,
    /// The shared hashes registered at any time in this run.
    registered: Mutex<HashSet<Hash32>>,
    /// A shared relation changed.
    pub(crate) nudge: Notify,
    /// The start-up wait is over: people are served (§3.5 rule 7).
    open: AtomicBool,
    daily: Mutex<Daily>,
}

impl Sharing {
    fn gate(&self) -> MutexGuard<'_, Gate> {
        self.gate.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn registered(&self) -> MutexGuard<'_, HashSet<Hash32>> {
        let held = self.registered.lock();
        held.unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether `hash` is of a token a person has: their offers are fetched by a rule of their own
    /// ([`Core::judge_offer`]).
    pub(crate) fn is_shared(&self, hash: &Hash32) -> bool {
        self.registered().contains(hash)
    }

    pub(crate) fn is_open(&self) -> bool {
        self.open.load(Ordering::SeqCst)
    }

    /// What was fetched from people today.
    pub(crate) fn daily(&self) -> MutexGuard<'_, Daily> {
        self.daily.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The service stopped: the next start waits again.
    pub(crate) fn clear(&self) {
        *self.gate() = Gate::default();
        self.open.store(false, Ordering::SeqCst);
        self.registered().clear();
    }
}

/// The wait after a start or a reconnection (§3.5 rule 7).
#[derive(Default)]
struct Gate {
    /// `None` until this run first looked.
    policy: Option<TokenPolicy>,
    /// The relay was reached in this run.
    reached: bool,
    /// And lost since.
    lost: bool,
}

impl Gate {
    /// Whether tokens may be registered at `now`, `wait` seconds after a start or a reconnection;
    /// `up` is the connection now and `changed` whether it changed since the last look.
    fn ready(&mut self, now: u64, wait: u64, up: bool, changed: bool) -> bool {
        // The policy waits `STARTUP_COMPARE`: a test's shorter wait moves its clock back.
        let from = (now + wait).saturating_sub(STARTUP_COMPARE);
        let policy = self
            .policy
            .get_or_insert_with(|| TokenPolicy::desktop(from));
        self.lost |= self.reached && (changed || !up);
        if up && self.lost {
            policy.reconnected(from);
            self.lost = false;
        }
        self.reached |= up;
        !self.lost && policy.ready(now)
    }
}

/// Whether the card of the own device `from` names the relay at `origin`.
fn on_relay(state: &State, from: &str, origin: &str) -> bool {
    let card = state
        .own_device(from)
        .and_then(|d| hex::decode(&d.card).ok());
    let card = card.and_then(|bytes| SignedCard::decode(&bytes).ok());
    card.is_some_and(|c| c.unverified().relays.iter().any(|r| r.origin == origin))
}

/// The hashes to register of what own devices shared: active and accepted relations of a device that
/// uses this device's relay.
fn wanted(state: &State) -> HashSet<Hash32> {
    let Some(relay) = &state.relay else {
        return HashSet::new();
    };
    let shared = state.shared.iter();
    shared
        .filter(|s| s.active && s.accepted && s.heard_lately(state::now()))
        .filter(|s| on_relay(state, &s.from, &relay.url))
        .filter_map(|s| state::token(&s.token_from_peer).ok())
        .map(|token| token_hash(&token))
        .collect()
}

/// The task that keeps one connection's registrations, for as long as its round of the receive loop.
pub(crate) struct Sharer(Option<JoinHandle<()>>);

impl Drop for Sharer {
    fn drop(&mut self) {
        if let Some(task) = &self.0 {
            task.abort();
        }
    }
}

impl Core {
    /// Keeps the shared tokens registered on `relay`; a phone registers none.
    pub(crate) fn share_at(&self, relay: Option<Arc<RelayClient>>) -> Sharer {
        let relay = relay.filter(|_| !mobile(self.inner.options.platform as u64));
        Sharer(relay.map(|relay| {
            let (core, relay) = (self.clone(), Arc::downgrade(&relay));
            tokio::spawn(core.keep_registered(relay))
        }))
    }

    async fn keep_registered(self, relay: Weak<RelayClient>) {
        let Some(mut connection) = relay.upgrade().map(|r| r.connection()) else {
            return;
        };
        let sharing = &self.inner.sharing;
        let mut registered = HashSet::new();
        let mut changed = false;
        loop {
            let up = *connection.borrow_and_update() == ConnectionState::Up;
            let wait = compare_wait().as_secs();
            let ready = sharing.gate().ready(state::now(), wait, up, changed);
            changed = false;
            sharing.open.store(ready, Ordering::SeqCst);
            let state = self.inner.store.load().ok().filter(|_| ready);
            let now = state.as_ref().map(wanted).unwrap_or_default();
            let add: Vec<Hash32> = now.difference(&registered).copied().collect();
            let remove: Vec<Hash32> = registered.difference(&now).copied().collect();
            if !add.is_empty() || !remove.is_empty() {
                let Some(relay) = relay.upgrade() else { return };
                // Known before the relay is, so that no offer slips through.
                sharing.registered().extend(&add);
                relay.register_tokens(&add, &remove);
                registered = now;
            }
            tokio::select! {
                next = connection.changed() => match next {
                    Ok(()) => changed = true,
                    Err(_) => return,
                },
                () = sharing.nudge.notified() => {}
                () = tokio::time::sleep(if ready { LOOK } else { TICK }) => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_suspended_pc_compares_again() {
        let mut gate = Gate::default();
        assert!(!gate.ready(1000, 60, false, false));
        assert!(!gate.ready(1059, 60, true, true));
        assert!(gate.ready(1060, 60, true, false));
        assert!(!gate.ready(5000, 60, false, true));
        assert!(!gate.ready(9000, 60, true, true));
        assert!(!gate.ready(9059, 60, true, false));
        assert!(gate.ready(9060, 60, true, false));
        // A cut and a return seen as one change.
        assert!(!gate.ready(9100, 60, true, true));
        assert!(gate.ready(9160, 60, true, false));
    }
}
