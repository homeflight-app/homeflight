//! What is kept of a send that ended, for a receipt that comes later (wire.md §5.2 rule 10).

use hf_delivery::SendState;
use hf_proto::common::Hash32;

use super::{History, Record};
use crate::api::Direction;

impl History {
    /// The send `id`, whatever became of it, also when the user cleared it.
    pub(crate) fn sent(&self, id: &str) -> Option<Record> {
        let mut records = self.records.iter().chain(&self.cleared);
        let sent = records.find(|r| r.id == id && r.direction == Direction::Sent);
        sent.cloned()
    }

    /// Keeps the `hash` of the manifest of the send `id`, whose sealed copy goes.
    pub(crate) fn keep_hash(&mut self, id: &str, hash: Hash32) {
        let mut records = self.records.iter_mut().chain(&mut self.cleared);
        let sent = records.find(|r| r.id == id && r.direction == Direction::Sent);
        if let Some(outbox) = sent.and_then(|r| r.outbox.as_mut()) {
            outbox.manifest_hash = Some(hash);
            self.save(crate::state::now());
        }
    }

    /// The send `id`, that expired or was cancelled, had arrived; `None` when it ended otherwise.
    pub(crate) fn arrived_late(&mut self, id: &str, now: u64) -> Option<Record> {
        let mut records = self.records.iter_mut();
        let record = records.find(|r| {
            r.id == id
                && r.direction == Direction::Sent
                && matches!(r.state, SendState::Expired(_) | SendState::Cancelled(_))
        })?;
        record.state = SendState::Delivered(now);
        record.updated = now;
        let record = record.clone();
        self.save(now);
        Some(record)
    }
}
