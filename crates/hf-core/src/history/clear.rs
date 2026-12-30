//! Clearing the list: what ended goes, and what a late receipt of a send still needs is kept out of sight.

use std::path::Path;

use hf_delivery::{FailReason, SendState};

use super::{History, Outbox, Record, copy_of, finished};
use crate::api::Direction;
use crate::outgoing::{OUTGOING_DIR, Spool};

/// How much later than its envelope a send may still get a receipt: a guardian says it for as long.
const LATE: u64 = 3600;

impl History {
    /// Forgets every record that ended, but those that go on. Whoever has something of a send is told that
    /// it may stop as long as its envelope lasts.
    ///
    /// # Errors
    /// What the disk says; then nothing is forgotten.
    pub(crate) fn clear(&mut self) -> Result<(), crate::Error> {
        let before = (self.records.clone(), self.cleared.clone());
        let records = std::mem::take(&mut self.records).into_iter();
        let (ended, others): (Vec<_>, _) =
            records.partition(|r| finished(&r.state) && !self.goes_on(r));
        self.records = others;
        self.cleared.extend(ended.into_iter().filter_map(rest));
        self.prune(crate::state::now());
        // The copy first: until the list itself is written, a start reads the one of before.
        let written = self.write(&copy_of(&self.path));
        let written = written.and_then(|()| self.write(&self.path));
        if written.is_err() {
            (self.records, self.cleared) = before;
        }
        written
    }

    /// Whether a phone's shell has not taken what arrived out of the inbox yet. Nothing else says that it is
    /// there, so its record stays for as long as it takes.
    pub(super) fn unsaved(&self, record: &Record) -> bool {
        self.phone && record.direction == Direction::Received && record.path.is_some()
    }

    /// Whether something is still to be done with `record`, which ended, so that neither clearing the list nor
    /// having none takes it: it is [`Self::unsaved`]; or it found no space, and goes on once there is some.
    pub(super) fn goes_on(&self, record: &Record) -> bool {
        let full = matches!(record.state, SendState::Failed(FailReason::NoSpace, _));
        let home = self.path.parent();
        self.unsaved(record) || full && home.is_some_and(|h| half_there(h, &record.id))
    }
}

/// Whether the device of the send `id` has a part of it, and what was sealed is in `home`.
pub(crate) fn half_there(home: &Path, id: &str) -> bool {
    let mut tid = [0; 16];
    let spool = hex::decode_to_slice(id, &mut tid)
        .is_ok()
        .then(|| Spool::open_in(&home.join(OUTGOING_DIR), tid));
    spool.is_some_and(|spool| spool.is_ok_and(|spool| spool.is_half_there()))
}

/// What a receipt needs of a send; nothing that says what it was.
fn rest(record: Record) -> Option<Record> {
    let outbox = record.outbox?;
    Some(Record {
        peer_name: String::new(),
        names: Vec::new(),
        bytes: 0,
        note: None,
        outbox: Some(Outbox {
            files: Vec::new(),
            ..outbox
        }),
        ..record
    })
}

/// Whether a receipt of the cleared send may still come at `now`.
pub(super) fn needed(record: &Record, now: u64) -> bool {
    let mut outbox = record.outbox.iter();
    outbox.any(|o| now < o.expires.saturating_add(LATE))
}
