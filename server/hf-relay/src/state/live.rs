//! Which connection of a mailbox is the live one.

use hf_proto::common::Id16;

use super::State;

impl State {
    /// The number of `id`'s live connection; a newer connection has a higher one.
    #[must_use]
    pub fn live_connection(&self, id: &Id16) -> Option<u64> {
        let tables = self.tables();
        let live = tables.mailboxes.get(id).and_then(|m| m.live.as_ref());
        live.map(|(number, _)| *number)
    }
}
