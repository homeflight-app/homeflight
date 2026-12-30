//! The objects already charged (§8.6, charging), remembered 24 hours with their length so that a repeat up to
//! that length is not charged again. An entry is made only once an object's bytes start to move and never for an
//! empty one; each IP prefix holds at most its share, and a full table forgets its oldest entry instead of refusing:
//! the cost is that an old object may be charged twice, never that nobody can send.

use std::collections::{BTreeMap, HashMap, VecDeque};

use hf_proto::common::Id16;

use super::Bucket;

/// `(payer bucket, transfer, n)`.
pub(super) type Object = (Bucket, Id16, u64);

/// The table: entries by object, by age and by prefix.
#[derive(Default)]
pub(super) struct Charged {
    /// Until when, the entry's sequence number, and the longest length charged.
    entries: HashMap<Object, (u64, u64, u64)>,
    /// Oldest first.
    order: BTreeMap<u64, (Object, [u8; 16])>,
    /// Sequence numbers of each prefix, oldest first.
    by_prefix: HashMap<[u8; 16], VecDeque<u64>>,
    next: u64,
}

impl Charged {
    /// The longest length charged for `object` in the last 24 hours, or 0.
    pub(super) fn charged_len(&self, object: &Object, now: u64) -> u64 {
        self.entries
            .get(object)
            .filter(|(until, _, _)| *until > now)
            .map_or(0, |(_, _, length)| *length)
    }

    /// Remembers `object` for `prefix` until `until`, making room as the module says.
    pub(super) fn insert(
        &mut self,
        object: Object,
        prefix: [u8; 16],
        until: u64,
        length: u64,
        (cap, per_prefix): (usize, usize),
    ) {
        if let Some((_, seq, _)) = self.entries.get(&object) {
            self.remove(*seq);
        }
        let mine = self.by_prefix.get(&prefix).map_or(0, VecDeque::len);
        if mine >= per_prefix
            && let Some(seq) = self.by_prefix.get(&prefix).and_then(|q| q.front().copied())
        {
            self.remove(seq);
        }
        if self.entries.len() >= cap
            && let Some(seq) = self.order.keys().next().copied()
        {
            self.remove(seq);
        }
        let seq = self.next;
        self.next += 1;
        self.entries.insert(object.clone(), (until, seq, length));
        self.order.insert(seq, (object, prefix));
        self.by_prefix.entry(prefix).or_default().push_back(seq);
    }

    fn remove(&mut self, seq: u64) {
        let Some((object, prefix)) = self.order.remove(&seq) else {
            return;
        };
        if self.entries.get(&object).is_some_and(|(_, s, _)| *s == seq) {
            self.entries.remove(&object);
        }
        if let Some(q) = self.by_prefix.get_mut(&prefix) {
            q.retain(|s| *s != seq);
            if q.is_empty() {
                self.by_prefix.remove(&prefix);
            }
        }
    }

    /// Forgets the entries older than 24 hours.
    pub(super) fn sweep(&mut self, now: u64) {
        let gone: Vec<u64> = self
            .entries
            .values()
            .filter(|(until, _, _)| *until <= now)
            .map(|(_, seq, _)| *seq)
            .collect();
        for seq in gone {
            self.remove(seq);
        }
    }

    /// Entries held.
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }
}
