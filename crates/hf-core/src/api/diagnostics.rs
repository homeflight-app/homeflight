//! What the diagnostics screen shows.

use crate::api::Core;

/// Counters since the [`Core`] was opened; never sent anywhere.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostics {
    /// Bytes on a direct path, sent and received.
    pub direct_bytes: u64,
    /// Bytes through a relay, sent and received.
    pub relay_bytes: u64,
    /// Whether the running service is connected to its relay.
    pub relay_connected: bool,
    /// The version of this engine.
    pub version: String,
}

impl Core {
    /// The counters and the state of the connection.
    #[must_use]
    pub fn diagnostics(&self) -> Diagnostics {
        let links = self.inner.links.borrow();
        Diagnostics {
            direct_bytes: self.inner.moved.direct_bytes(),
            relay_bytes: self.inner.moved.relay_bytes(),
            relay_connected: links
                .as_ref()
                .is_some_and(|l| l.relay().is_some_and(|r| r.connected())),
            version: env!("CARGO_PKG_VERSION").into(),
        }
    }
}
