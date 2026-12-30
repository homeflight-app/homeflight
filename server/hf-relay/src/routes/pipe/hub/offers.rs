//! The `PUT`s that wait for a device to connect (§8.6 rule 4): each is offered once to each connection.

use hf_proto::common::{Hash32, Id16};
use hf_proto::relay::PipeOffer;

use super::{Hub, Key, Waiter};

impl Hub {
    /// Notes that the `PUT` waiting for `key` is offered to the connection `conn`; `false` when it, or a
    /// newer one, already was, or nothing waits.
    #[must_use]
    pub fn mark_offered(&self, key: &Key, conn: u64) -> bool {
        match self.waiters().get_mut(key) {
            Some(Waiter::Put(p)) if p.offered < conn => {
                p.offered = conn;
                true
            }
            _ => false,
        }
    }

    /// The offers, in arrival order, of the `PUT`s waiting in `mailbox` whose token `registered` takes and
    /// that the connection `conn` has not had; they count as had from now.
    #[must_use]
    pub fn unoffered(
        &self,
        mailbox: &Id16,
        conn: u64,
        registered: impl Fn(&Hash32) -> bool,
    ) -> Vec<PipeOffer> {
        let mut found = Vec::new();
        for (key, waiter) in self.waiters().iter_mut() {
            let Waiter::Put(p) = waiter else { continue };
            if key.0 != *mailbox || p.offered >= conn || !registered(&p.token) {
                continue;
            }
            p.offered = conn;
            let offer = PipeOffer {
                transfer: key.1,
                n: key.2,
                length: p.length,
                token_hash: p.token,
                ..PipeOffer::default()
            };
            found.push((p.id, offer));
        }
        found.sort_by_key(|(id, _)| *id);
        found.into_iter().map(|(_, offer)| offer).collect()
    }
}
