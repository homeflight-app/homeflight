//! What a [`Spool`] under `held/` does differently: it is a hold, which a guardian keeps for another device.

use std::fs;
use std::time::UNIX_EPOCH;

use hf_crypto::kdf::hash;
use hf_proto::common::Hash32;

use super::{RECORD, Spool};

/// Folder under the home where the holds live.
pub(crate) const HELD_DIR: &str = "held";

impl Spool {
    /// Whether it is a hold.
    pub(crate) fn is_hold(&self) -> bool {
        self.dir
            .parent()
            .is_some_and(|root| root.ends_with(HELD_DIR))
    }

    /// The hash of the head: what the `ack` of a guardian that keeps all of it names (wire.md §5.2 rule 8).
    pub(crate) fn head_hash(&self) -> Option<Hash32> {
        self.head.as_deref().map(hash)
    }

    /// Puts the objects in the order of their index, which a `chunk-retry` counts on: a hold keeps them
    /// as they came.
    pub(crate) fn in_order(&mut self) {
        self.record.objects.sort_unstable_by_key(|(n, ..)| *n);
    }

    /// Unix seconds when the last object was first taken: the record is not written after that.
    pub(crate) fn pushed_at(&self) -> Option<u64> {
        if self.delivered() <= self.len() as u64 {
            return None;
        }
        let written = fs::metadata(self.dir.join(RECORD)).ok()?.modified().ok()?;
        Some(written.duration_since(UNIX_EPOCH).ok()?.as_secs())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_hold_filled_out_of_order_is_pushed_in_order() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path().join(HELD_DIR);
        let mut spool = Spool::create_in(&root, [1; 16], "", 9, "c", 100, 200).unwrap();
        spool.set_head(vec![0]).unwrap();
        spool.add(2, b"two").unwrap();
        spool.add(1, b"one").unwrap();
        assert!(spool.is_hold());
        spool.in_order();
        assert_eq!(spool.object_at(1).unwrap(), (1, b"one".to_vec()));
        assert_eq!(spool.object_at(2).unwrap(), (2, b"two".to_vec()));
        assert_eq!(spool.pushed_at(), None);
        assert!(spool.note(2).unwrap());
        // Reopened in the new order, its end is still the end of the file.
        let opened = Spool::open_in(&root, [1; 16]).unwrap();
        assert_eq!(opened.bytes(), 7);
        assert!(opened.pushed_at().is_some());
    }
}
