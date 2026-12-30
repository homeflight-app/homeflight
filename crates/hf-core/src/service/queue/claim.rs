//! Who works on a send.

use hf_proto::common::Id16;

use crate::api::Core;
use crate::error::Error;

/// The right to work on one send; dropping it, also by aborting its task, gives it back.
pub(crate) struct Claim {
    pub(super) core: Core,
    pub(super) id: String,
}

impl Claim {
    pub(crate) fn id(&self) -> &str {
        &self.id
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        let queue = &self.core.inner.queue;
        queue.active().remove(&self.id);
        queue.missed().remove(&self.id);
    }
}

impl Core {
    /// The claim on the send `id`; `None` when it is being worked on.
    pub(crate) fn claim(&self, id: &str) -> Option<Claim> {
        let mut active = self.inner.queue.active();
        if active.contains_key(id) {
            return None;
        }
        active.insert(id.to_owned(), None);
        Some(Claim {
            core: self.clone(),
            id: id.to_owned(),
        })
    }
}

/// The 16 bytes of a listed send's id.
pub(crate) fn tid(id: &str) -> Result<Id16, Error> {
    let bytes = hex::decode(id)?;
    bytes
        .as_slice()
        .try_into()
        .map_err(|_| Error::Usage(format!("invalid send id: {id}")))
}
