//! Homeflight's relay had another address before: a device that kept it takes the one of now by itself, once.

use std::time::Duration;

use crate::api::Core;
use crate::state::{Relay, Store};

/// The address of before. A device with any other, or with none, is left alone.
const BEFORE: &str = "https://relay.homeflight.app:8443";
/// The one of now: the default of the apps.
const NOW: &str = "https://relay.homeflight.app";

/// How long one try takes at most: a firewall may answer nothing at all.
const TRY: Duration = Duration::from_secs(15);
/// The wait after the first try that fails, and the longest.
const FIRST: Duration = Duration::from_secs(2);
const LAST: Duration = Duration::from_mins(2);

impl Core {
    /// Goes from [`BEFORE`] to [`NOW`], for as long as the service runs or until it is done.
    pub(crate) async fn follow_homeflight(self) {
        // The state is also that of a process without iroh, which cannot keep the iroh relay it announces.
        if cfg!(feature = "iroh") {
            let now = Relay {
                url: NOW.into(),
                ..Relay::default()
            };
            self.follow_from(BEFORE, &now).await;
        }
    }

    /// Tries to go from the relay `old` to `new` until it works, after a wait that grows, and at once when the
    /// network changes. Until then `old` stays, and nobody is told of a try that failed.
    async fn follow_from(&self, old: &str, new: &Relay) {
        let looks = self.looks();
        let mut wait = FIRST;
        let kept = |relay: Relay| relay.url == old;
        while (self.inner.store.load()).is_ok_and(|s| s.relay.is_some_and(kept)) {
            // Made here, it also hears what happens during the try.
            let looked = looks.notified();
            let done = tokio::time::timeout(TRY, Box::pin(self.replace_relay(old, new))).await;
            if matches!(done, Ok(Ok(()))) {
                return;
            }
            tokio::select! {
                () = tokio::time::sleep(wait) => wait = (wait * 2).min(LAST),
                () = looked => wait = FIRST,
            }
        }
    }
}

#[cfg(test)]
mod tests;
