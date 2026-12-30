//! How many bytes went each way, for the diagnostics screen. In memory only, never sent.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use hf_proto::common::{Id16, PublicKey};

/// The counters of one [`crate::api::Core`].
#[derive(Default)]
pub(crate) struct Moved {
    /// Bytes on an iroh direct path, sent and received.
    direct: AtomicU64,
    /// Bytes through the relay pipe or the iroh relay, sent and received.
    relayed: AtomicU64,
    /// The identities whose last object from this device went on an iroh direct path.
    straight: Mutex<HashSet<PublicKey>>,
    /// The transfers that wait for the user: their chunks are neither read nor counted.
    held: Mutex<HashSet<Id16>>,
}

impl Moved {
    pub(crate) fn sent(&self, to: PublicKey, bytes: u64, relayed: bool) {
        self.received(bytes, relayed);
        if relayed {
            self.straight().remove(&to);
        } else {
            self.straight().insert(to);
        }
    }

    /// Holds `transfer` back.
    pub(crate) fn hold(&self, transfer: Id16) {
        self.held().insert(transfer);
    }

    /// Holds back `transfers` and no other.
    pub(crate) fn hold_only(&self, transfers: impl Iterator<Item = Id16>) {
        *self.held() = transfers.collect();
    }

    pub(crate) fn is_held(&self, transfer: &Id16) -> bool {
        self.held().contains(transfer)
    }

    fn held(&self) -> MutexGuard<'_, HashSet<Id16>> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn received(&self, bytes: u64, relayed: bool) {
        let count = if relayed { &self.relayed } else { &self.direct };
        count.fetch_add(bytes, Ordering::Relaxed);
    }

    pub(crate) fn direct_bytes(&self) -> u64 {
        self.direct.load(Ordering::Relaxed)
    }

    pub(crate) fn relay_bytes(&self) -> u64 {
        self.relayed.load(Ordering::Relaxed)
    }

    /// Whether the last object sent to `identity` went directly. One that did not proves nothing: a
    /// connection often begins through the relay.
    pub(crate) fn went_straight(&self, identity: &PublicKey) -> bool {
        self.straight().contains(identity)
    }

    fn straight(&self) -> MutexGuard<'_, HashSet<PublicKey>> {
        self.straight.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
