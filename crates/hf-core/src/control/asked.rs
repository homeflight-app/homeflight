//! What a send was asked for again, and what it put since its last head.

use std::collections::{HashMap, HashSet};

use crate::transfers::{BROKE, REOPENED};

/// The chunks asked of one send.
#[derive(Debug, Default)]
pub struct Asked {
    /// Times each chunk was asked for again.
    pub(super) times: HashMap<u64, u8>,
    put: HashSet<u64>,
    /// The last `chunk-retry` says for certain that data came broken: most ask for a chunk that did not
    /// come, or that waited for the user's yes.
    pub(crate) broke: bool,
}

impl Asked {
    /// Object `n` was put; a head starts over.
    pub(crate) fn put(&mut self, n: u64) {
        if n == 0 {
            self.put.clear();
        } else {
            self.put.insert(n);
        }
    }

    pub(super) fn note(&mut self, attempt: u64) {
        self.broke = attempt == BROKE;
    }

    /// Whether this `chunk-retry` came of the head, before the chunk that followed it could arrive
    /// (wire.md §4.6 step 9). True once for each chunk put.
    pub(super) fn is_old(&mut self, chunks: &[u64], attempt: u64) -> bool {
        attempt == REOPENED && matches!(chunks, [chunk] if self.put.remove(chunk))
    }
}
