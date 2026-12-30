//! The tasks that go on aside of whoever began them. The core owns every one that may save its state:
//! once [`Core::stop`] returned they are over, and nothing is written behind its back.

use std::future::Future;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::task::{AbortHandle, JoinSet};
use tokio::time::timeout;

use crate::api::Core;

/// What a stop gives those that keep what was heard, together, before it aborts the rest. No longer:
/// after they save they wait up to 8 s for an `ack` to leave, `changes` may be held across the network,
/// and a phone stops in seconds. A save is not cut: none awaits between its load and its write, and an
/// `ack` leaves only after it. An abort can lose a `revoked`, a decline or guardians heard while
/// `changes` stays held, as when the process dies there.
const GRACE: Duration = Duration::from_secs(1);

#[derive(Default)]
struct Tasks {
    /// They keep what was heard.
    heard: JoinSet<()>,
    /// What they do is done again at the next occasion: a stop does not wait for them.
    spare: JoinSet<()>,
    /// The user asked for them: they run on a stopped core too, until the next [`Core::stop`].
    asked: JoinSet<()>,
    /// The service stopped: a connection that is still ending adds nothing.
    closed: bool,
}

#[derive(Default)]
pub(crate) struct Aside(Mutex<Tasks>);

impl Aside {
    fn tasks(&self) -> MutexGuard<'_, Tasks> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes tasks again after a stop.
    pub(crate) fn open(&self) {
        self.tasks().closed = false;
    }

    /// Runs `task` until it ends or [`Core::stop`] is called. It must not call that: the stop waits.
    pub(crate) fn asked(&self, task: impl Future<Output = ()> + Send + 'static) -> AbortHandle {
        add(&mut self.tasks().asked, task)
    }

    pub(crate) fn take_asked(&self) -> JoinSet<()> {
        std::mem::take(&mut self.tasks().asked)
    }

    /// Ends those that nothing is lost with.
    pub(crate) async fn end_spare(&self) {
        let mut spare = std::mem::take(&mut self.tasks().spare);
        spare.shutdown().await;
    }

    /// Ends all but the asked ones and takes no more; at once when nothing heard is being kept.
    pub(crate) async fn end(&self) {
        let mut heard = {
            let mut tasks = self.tasks();
            tasks.closed = true;
            std::mem::take(&mut tasks.heard)
        };
        self.end_spare().await;
        // Late or not, what is left is aborted and awaited.
        let _ = timeout(GRACE, async { while heard.join_next().await.is_some() {} }).await;
        heard.shutdown().await;
    }
}

fn add(set: &mut JoinSet<()>, task: impl Future<Output = ()> + Send + 'static) -> AbortHandle {
    // Those that ended are forgotten.
    while set.try_join_next().is_some() {}
    set.spawn(task)
}

impl Core {
    /// Runs `task`, which keeps something heard, until it ends or the service stops. It must neither
    /// call [`Core::stop`] nor give back a borrowed service: the stop waits for it.
    pub(crate) fn aside(&self, task: impl Future<Output = ()> + Send + 'static) {
        let mut tasks = self.inner.aside.tasks();
        if !tasks.closed {
            add(&mut tasks.heard, task);
        }
    }

    /// [`Core::aside`] for what is done again if it is cut: a stop ends it at once.
    pub(crate) fn spare(&self, task: impl Future<Output = ()> + Send + 'static) {
        let mut tasks = self.inner.aside.tasks();
        if !tasks.closed {
            add(&mut tasks.spare, task);
        }
    }
}
