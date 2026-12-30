//! What a [`Spool`] being sent tells: the state of the send, and that its bytes move.

use hf_delivery::{FailReason, SendState};
use tokio::sync::watch;

use super::Spool;

/// What hears the states of a send.
pub(super) type Tell = Box<dyn Fn(SendState) + Send + Sync>;

impl Spool {
    /// The bytes that have left of the object on its way; it changes with every state told too, so a send
    /// whose `moved` is silent has stopped.
    pub(crate) fn moved(&self) -> &watch::Sender<u64> {
        &self.moved
    }

    pub(crate) fn on_state(&mut self, tell: impl Fn(SendState) + Send + Sync + 'static) {
        self.tell = Some(Box::new(tell));
    }

    pub(crate) fn tell(&self, state: SendState) {
        self.moved.send_modify(|_| {});
        if let Some(tell) = &self.tell {
            tell(state);
        }
    }

    pub(crate) fn tell_if(&self, so: bool, state: SendState) {
        if so {
            self.tell(state);
        }
    }

    /// Tells that the recipient rejected a block too often: the only way reading an answer fails.
    pub(crate) fn tell_damaged(&self) {
        let now = crate::state::now();
        self.tell(SendState::Failed(FailReason::Damaged, now));
    }

    /// Objects go again: as damaged only when they `broke`.
    pub(crate) fn tell_again(&self, broke: bool) {
        if broke {
            self.tell(SendState::Retrying);
        } else {
            self.tell_progress();
        }
    }

    /// Tells the percentage of the objects, head included, already delivered.
    pub(crate) fn tell_progress(&self) {
        self.tell(SendState::Sending(self.percent(0)));
    }

    /// The percentage while object `pos`, of `length` bytes, is on its way. `None` once all of it left, or
    /// when every object had gone and only the `ack` is missing.
    pub(crate) fn percent_at(&self, pos: u64, length: u64) -> Option<u8> {
        let left = *self.moved.borrow();
        if left >= length || self.delivered() > self.len() as u64 {
            return None;
        }
        // An object sent again adds nothing.
        let new = pos == self.delivered();
        Some(self.percent(if new { left * 100 / length } else { 0 }))
    }

    /// The percentage delivered, plus `part` percent of one more object.
    fn percent(&self, part: u64) -> u8 {
        let percent = (self.delivered() * 100 + part) / (1 + self.len() as u64);
        u8::try_from(percent.min(100)).unwrap_or(100)
    }
}
