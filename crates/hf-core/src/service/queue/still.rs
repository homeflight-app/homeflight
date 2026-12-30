//! A send whose bytes stopped, long before its push is given up: it is not told as on its way until they
//! move again.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use hf_delivery::{SendState, WaitReason};
use hf_proto::common::Id16;
use tokio::sync::watch;

use crate::api::Core;
use crate::links::ALL_LEFT;
use crate::service::set_state;

/// How often the connection to the relay is looked at while an answer is waited for.
const LOOK: Duration = Duration::from_secs(1);

/// How many times longer the relay has to answer once everything left.
const ANSWER: u32 = 3;

/// What a push told last.
#[derive(Default)]
struct Told {
    percent: Option<u8>,
    /// It is told as waiting although the push goes on.
    hidden: bool,
}

/// What a push told last, shared with who tells it.
#[derive(Clone, Default)]
pub(super) struct Still(Arc<Mutex<Told>>);

impl Still {
    /// The push says `state` itself.
    pub(super) fn said(&self, state: &SendState) {
        let percent = match state {
            SendState::Sending(percent) => Some(*percent),
            _ => None,
        };
        *self.told() = Told {
            percent,
            hidden: false,
        };
    }

    /// Whether it was told as on its way, and is no longer.
    fn hide(&self) -> bool {
        let mut told = self.told();
        let hides = told.percent.is_some() && !told.hidden;
        told.hidden |= hides;
        hides
    }

    /// The percentage to tell again, when it was hidden.
    fn show(&self) -> Option<u8> {
        let mut told = self.told();
        let was = std::mem::take(&mut told.hidden);
        told.percent.filter(|_| was)
    }

    fn told(&self) -> MutexGuard<'_, Told> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Has no watch posted for the send while it is told as waiting; dropped too when the push is aborted.
struct Pushed(Core, Id16);

impl Pushed {
    fn hidden(&self, hidden: bool) {
        let mut still = self.0.inner.queue.still();
        if hidden {
            still.insert(hex::encode(self.1));
        } else {
            still.remove(&hex::encode(self.1));
        }
    }
}

impl Drop for Pushed {
    fn drop(&mut self) {
        if self.0.inner.queue.still().remove(&hex::encode(self.1)) {
            // It may wait in earnest now.
            self.0.inner.watching.notify_one();
        }
    }
}

impl Core {
    /// What `push` ends with. Meanwhile the send `id` waits for the other side as soon as its bytes do not
    /// move for `limit`, and is on its way again when they do.
    pub(super) async fn told_still<T>(
        &self,
        id: Id16,
        push: impl Future<Output = T>,
        still: Still,
        mut moved: watch::Receiver<u64>,
        limit: Duration,
    ) -> T {
        tokio::pin!(push);
        let pushed = Pushed(self.clone(), id);
        let mut quiet = false;
        loop {
            let left = *moved.borrow_and_update();
            tokio::select! {
                biased;
                done = &mut push => return done,
                _ = moved.changed() => {
                    quiet = false;
                    if let Some(percent) = still.show() {
                        set_state(self, id, SendState::Sending(percent));
                        pushed.hidden(false);
                    }
                }
                () = self.stopped(left, limit), if !quiet => {
                    quiet = true;
                    if still.hide() {
                        pushed.hidden(true);
                        set_state(self, id, SendState::Waiting(WaitReason::DeviceOn));
                    }
                }
            }
        }
    }

    /// Ends after `limit`; when all has left and the relay is there, its answer has longer, as on a slow
    /// network the sockets still hold what left. Never before a first byte: a phone may be waking up.
    async fn stopped(&self, left: u64, limit: Duration) {
        if left == 0 {
            return std::future::pending().await;
        }
        tokio::time::sleep(limit).await;
        if left != ALL_LEFT {
            return;
        }
        let answer = async {
            while self.diagnostics().relay_connected {
                tokio::time::sleep(LOOK).await;
            }
        };
        let _ = tokio::time::timeout(limit * ANSWER, answer).await;
    }
}
