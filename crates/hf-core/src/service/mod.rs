//! The service [`Core::start`] runs until [`Core::stop`]: receiving, restarted when it fails, over
//! connections that the sends share.

mod address;
pub(crate) mod aside;
mod cards;
mod folders;
pub(crate) mod foreign;
pub(crate) mod greet;
mod hold;
mod late;
pub(crate) mod links;
mod look;
pub(crate) mod moved;
#[cfg(feature = "iroh")]
mod near;
pub(crate) mod pending;
pub(crate) mod queue;
#[cfg(test)]
mod refused_tests;
pub(crate) mod relations;
pub(crate) mod rotation;
pub(crate) mod shared;
pub(crate) mod waits;

use std::sync::atomic::Ordering;
use std::sync::{MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use hf_delivery::{SendState, WaitReason};
use hf_proto::common::Id16;
use tokio::task::JoinHandle;

use crate::api::{Core, Direction, Event};
use crate::history::{Record, finished};
use crate::report::Silent;
use crate::state::{self, Store};

/// The first wait before receiving is started again.
const RETRY_MIN: Duration = Duration::from_secs(1);

/// The longest wait; a run that lasted this long starts over from [`RETRY_MIN`].
const RETRY_MAX: Duration = Duration::from_mins(1);

/// Who the running service is for. Changed only while [`Core`]'s `service` lock is held.
#[derive(Default)]
pub(crate) struct Lease {
    /// [`Core::start`] asked for it, and no [`Core::stop`] since.
    app: bool,
    /// The [`Core::receive_now`] calls that use it.
    takers: u32,
    /// The times [`Core::stop`] was called.
    stops: u64,
}

impl Core {
    /// Starts receiving and the sender's queue in the background. When they run already it looks now at the
    /// relay, the network and what waits: a phone calls it each time the app comes to the front and each time
    /// the system gives it a network. Cheap to call often.
    pub async fn start(&self) {
        let mut service = self.inner.service.lock().await;
        self.lease().app = true;
        if service.is_some() {
            self.look_now();
        }
        self.launch(&mut service).await;
        // Not for a borrowed session: with no user there to see the emojis, the channel stays free.
        self.keep_inviting().await;
    }

    /// Connects to the invitations' channels at once, if the app runs: with no user there to see the
    /// emojis, a push alone takes no channel.
    pub(crate) async fn meet_again(&self) {
        let _service = self.inner.service.lock().await;
        if self.lease().app {
            self.keep_inviting().await;
            self.inner.invited.notify_waiters();
        }
    }

    /// Ends what [`Core::start`] started, the sends, the pairings and the connections.
    pub async fn stop(&self) {
        let mut service = self.inner.service.lock().await;
        {
            let mut lease = self.lease();
            lease.app = false;
            lease.stops += 1;
        }
        self.tear_down(&mut service).await;
        // Last: the service takes up the invitations.
        self.end_pairings().await;
    }

    /// What [`Core::borrow_service`] and [`Core::stopped_since`] take.
    pub(crate) fn stops(&self) -> u64 {
        self.lease().stops
    }

    /// Takes the service for a while, started if need be; `false`, and nothing taken, when it was
    /// stopped after `stops`.
    pub(crate) async fn borrow_service(&self, stops: u64) -> bool {
        let mut service = self.inner.service.lock().await;
        if self.stopped_since(stops) {
            return false;
        }
        self.lease().takers += 1;
        self.launch(&mut service).await;
        true
    }

    /// Gives it back: the last one stops it, unless the app wants it.
    pub(crate) async fn return_service(&self) {
        let mut service = self.inner.service.lock().await;
        let unwanted = {
            let mut lease = self.lease();
            lease.takers = lease.takers.saturating_sub(1);
            lease.takers == 0 && !lease.app
        };
        if unwanted && service.is_some() {
            self.tear_down(&mut service).await;
        }
    }

    pub(crate) fn stopped_since(&self, stops: u64) -> bool {
        self.stops() != stops
    }

    fn lease(&self) -> MutexGuard<'_, Lease> {
        let lease = self.inner.lease.lock();
        lease.unwrap_or_else(PoisonError::into_inner)
    }

    async fn launch(&self, service: &mut Option<JoinHandle<()>>) {
        if service.is_none() {
            // Aborted, a refill did not take its peer off.
            self.inner.refills.peers().clear();
            self.inner.aside.open();
            self.inner.queue.given.open(&self.inner.options.home);
            // A removal may have been cut.
            if let Ok(state) = self.inner.store.load() {
                self.purge_owed(&state);
            }
            self.recover();
            let mut sends = self.inner.sends.lock().await;
            sends.spawn(self.clone().keep_sending());
            sends.spawn(self.clone().keep_watching());
            sends.spawn(self.clone().keep_looking());
            sends.spawn(self.clone().follow_homeflight());
            drop(sends);
            let core = self.clone();
            *service = Some(tokio::spawn(async move { core.keep_receiving().await }));
        }
    }

    async fn tear_down(&self, service: &mut Option<JoinHandle<()>>) {
        // First: without the connections a refill would take the pipe, and leave there an offer that goes
        // with it.
        self.inner.aside.end_spare().await;
        self.inner.sends.lock().await.shutdown().await;
        if let Some(task) = service.take() {
            task.abort();
            let _ = task.await;
        }
        self.inner.aside.end().await;
        // The loop may have added sends after the first time, before it ended.
        self.inner.sends.lock().await.shutdown().await;
        self.disconnected();
        self.inner.relations.clear();
        *self.taken() = None;
        // Repeats of a card or folders are counted per start.
        self.inner.said.clear();
        self.inner.waits.clear();
        self.inner.sharing.clear();
    }

    /// Forgets the connections, and with them whatever was being received over them.
    pub(crate) fn disconnected(&self) {
        if self.inner.links.send_replace(None).is_some() {
            self.lan_changed();
        }
        self.inner.receiving.store(false, Ordering::Relaxed);
    }

    async fn keep_receiving(&self) {
        let mut wait = RETRY_MIN;
        loop {
            let started = Instant::now();
            // Without `once` this returns only when it fails: whatever it was, try again.
            let _ = self.receive(&Silent, false).await;
            if started.elapsed() >= RETRY_MAX {
                wait = RETRY_MIN;
            }
            tokio::time::sleep(wait).await;
            wait = (wait * 2).min(RETRY_MAX);
        }
    }
}

/// Lists a new send or receive and tells the shell.
pub(crate) fn add_record(core: &Core, record: Record) {
    if record.direction == Direction::Received {
        core.inner.arrivals.fetch_add(1, Ordering::Relaxed);
    }
    let transfer = core.told(&record);
    core.history().put(record);
    core.inner
        .options
        .events
        .on_event(Event::Transfer(transfer));
}

/// The one way a send changes state: its record is updated and the shell told.
pub(crate) fn set_state(core: &Core, tid: Id16, to: SendState) {
    // The list is unlocked before the shell is called: it may ask for it.
    let record = core.history().update(&hex::encode(tid), to, state::now());
    if let Some(record) = record {
        tell(core, &record);
    }
}

/// Tells the shell and the watches of a send that changed.
pub(crate) fn tell(core: &Core, record: &Record) {
    watch_news(core, &record.state);
    let events = &core.inner.options.events;
    events.on_event(Event::Transfer(core.told(record)));
}

/// Counts a delivery for [`Core::send_now`] and tells the watches of a send that waits or ended.
fn watch_news(core: &Core, state: &SendState) {
    if matches!(state, SendState::Delivered(_)) {
        core.inner.delivered.fetch_add(1, Ordering::Relaxed);
    }
    let waits = matches!(
        state,
        SendState::Waiting(WaitReason::DeviceOn | WaitReason::OpensApp)
    );
    if waits || finished(state) {
        core.inner.watching.notify_one();
    }
}
