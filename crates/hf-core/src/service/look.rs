//! "Look now": what was given up for a while is tried again at once, when the app comes to the front, the
//! network changes or the computer wakes.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use tokio::sync::Notify;

use crate::api::Core;

/// How often the clock is looked at.
const TICK: Duration = Duration::from_secs(5);
/// A tick that took this long more was slept through, by the computer or by this process alone.
const SLEPT: Duration = Duration::from_secs(10);

/// Whether between `before` and `now` more passed than a [`TICK`] takes. By the clock on the wall: on some
/// systems the other one stops while the computer sleeps.
fn slept(before: SystemTime, now: SystemTime) -> bool {
    now.duration_since(before)
        .is_ok_and(|passed| passed >= TICK + SLEPT)
}

impl Core {
    /// Looks at the relay, the network, the queue and the mailbox now. Cheap: each does one thing at a time.
    pub(crate) fn look_now(&self) {
        self.inner.looked.notify_waiters();
        self.inner.queue.back.notify_one();
        self.inner.queue.mail.nudge.notify_one();
        if let Some(links) = &*self.inner.links.borrow() {
            links.look_now();
        }
    }

    /// Marked each time the started service looks again at the network, because it changed or the computer
    /// woke: what a shell tries by itself is worth another try. Whoever waits for it does not hold the engine.
    #[must_use]
    pub fn looks(&self) -> Arc<Notify> {
        Arc::clone(&self.inner.looked)
    }

    /// Looks by itself, for as long as the service runs.
    pub(crate) async fn keep_looking(self) {
        let mut changed = std::pin::pin!(self.keep_watching_network());
        loop {
            let before = SystemTime::now();
            tokio::select! {
                () = tokio::time::sleep(TICK) => if slept(before, SystemTime::now()) {
                    self.look_now();
                },
                () = &mut changed => {}
            }
        }
    }

    /// Never ends.
    async fn keep_watching_network(&self) {
        #[cfg(feature = "iroh")]
        if let Some(mut network) = hf_transport_iroh::Network::watch().await {
            loop {
                network.changed().await;
                self.look_now();
            }
        }
        std::future::pending::<()>().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_tick_that_was_slept_through_counts() {
        let before = SystemTime::now();
        assert!(!slept(before, before + TICK));
        assert!(!slept(before, before - SLEPT));
        assert!(slept(before, before + Duration::from_mins(2)));
    }
}
