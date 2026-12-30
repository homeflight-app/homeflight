//! The pairs that only the other side may have: its last message of the pairing may be the one that was lost.

use super::{Device, State};

/// How long a pair whose other side never answered is kept for it to show that it has it.
const HALF: u64 = 7 * 24 * 3600;

impl State {
    fn halves(&self) -> impl Iterator<Item = &Device> {
        let now = super::now();
        let kept = move |d: &&Device| now < d.paired.saturating_add(HALF);
        self.half.iter().filter(kept)
    }

    /// Forgets the half pairs whose time is over; whether there were.
    pub(super) fn drop_old_halves(&mut self, now: u64) -> bool {
        let before = self.half.len();
        self.half.retain(|d| now < d.paired.saturating_add(HALF));
        self.half.len() < before
    }

    /// The paired devices, and those that may have the pair without this one knowing: what these tag with its
    /// token says that they do.
    pub(crate) fn heard_devices(&self) -> impl Iterator<Item = &Device> {
        self.devices.iter().chain(self.halves())
    }

    /// The pairs that wait for the other side to show that it has them.
    pub(crate) fn waiting_pairs(&self) -> impl Iterator<Item = &Device> {
        let next = self.devices.iter().filter_map(|d| d.next.as_deref());
        next.chain(self.halves())
    }

    /// Whether `token` is that of the pair that waits for `identity`, hex.
    pub(crate) fn waits_for(&self, identity: &str, token: [u8; 16]) -> bool {
        let mut waiting = self.waiting_pairs().filter(|d| d.identity == identity);
        waiting.any(|d| super::token(&d.issued).is_ok_and(|t| t == token))
    }
}
