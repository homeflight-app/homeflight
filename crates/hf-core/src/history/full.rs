//! The sends that ended for want of space, and may go on.

use hf_delivery::{FailReason, SendState, WaitReason};

use super::{History, Record};
use crate::api::{Direction, device_of};

impl History {
    fn full(&mut self, id: &str) -> Option<&mut Record> {
        self.records.iter_mut().find(|r| {
            r.id == id
                && r.direction == Direction::Sent
                && matches!(r.state, SendState::Failed(FailReason::NoSpace, _))
        })
    }

    /// Whether the send `id` ended for want of space.
    pub(crate) fn is_full(&mut self, id: &str) -> bool {
        self.full(id).is_some()
    }

    /// Cancels the send `id` that ended for want of space; `None` when it did not.
    pub(crate) fn cancel_full(&mut self, id: &str, now: u64) -> Option<Record> {
        let record = self.full(id)?;
        record.state = SendState::Cancelled(now);
        record.updated = now;
        let record = record.clone();
        self.save(now);
        Some(record)
    }

    /// Takes up the send `id` to `peer` that ended for want of space there; `None` when it did not.
    pub(crate) fn resume(&mut self, id: &str, peer: &str, now: u64) -> Option<Record> {
        let record = self.full(id).filter(|r| {
            device_of(&r.peer) == peer && r.outbox.as_ref().is_some_and(|o| now < o.expires)
        })?;
        record.state = SendState::Waiting(WaitReason::DeviceOn);
        record.updated = now;
        let record = record.clone();
        self.save(now);
        Some(record)
    }
}
