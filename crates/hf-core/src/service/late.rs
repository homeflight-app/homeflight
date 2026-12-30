//! What a guardian brings a sender that was off: the target's word that it has a send.

use hf_proto::common::{Id16, PublicKey};

use super::hold::guardian_name;
use super::tell;
use crate::api::{Core, device_of};
use crate::control;
use crate::history::finished;
use crate::outgoing::Spool;
use crate::state::Store;

impl Core {
    /// Takes the `ack` the target of the send `transfer` signed to the guardian `from`, which brings it: the
    /// target's word, not the guardian's, makes the send delivered (wire.md §4.6), also one that expired or
    /// was cancelled. The guardian is told each time, so that it stops.
    pub(crate) async fn take_receipt(self, from: PublicKey, transfer: Id16, receipt: Vec<u8>) {
        let (id, guardian) = (hex::encode(transfer), hex::encode(from));
        let Some(sent) = self.history().sent(&id) else {
            return;
        };
        let target = device_of(&sent.peer);
        let state = self.inner.store.load().unwrap_or_default();
        let by = hex::decode(target).ok().and_then(|by| by.try_into().ok());
        let spool = Spool::open(&self.home(), transfer).ok();
        let (kept, holder) = sent.outbox.map(|o| (o.manifest_hash, o.held_by)).unzip();
        let hash = spool.and_then(|s| s.manifest_hash()).or(kept.flatten());
        let (Some(by), Some(hash)) = (by, hash) else {
            return;
        };
        if guardian_name(&state, &guardian, target).is_none()
            || control::receipt::read(&receipt, &by, &from) != Some((transfer, hash))
        {
            return;
        }
        // The others that hold it are to know too.
        let holders = [holder.flatten(), Some(guardian)].into_iter().flatten();
        self.release(transfer, holders, hash);
        if !finished(&sent.state) {
            self.confirmed(transfer).await;
        }
        // It may have ended meanwhile.
        self.arrived_late(&id);
    }

    /// Lists as delivered the send `id`, which its target has, when it expired or was cancelled.
    pub(crate) fn arrived_late(&self, id: &str) {
        let late = self.history().arrived_late(id, crate::state::now());
        if let Some(record) = late {
            tell(self, &record);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
