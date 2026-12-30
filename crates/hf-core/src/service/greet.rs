//! A device that comes back says so to every paired one: what waits for it at their end goes when they
//! hear from it, not at their queue's next look, which may be minutes off.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use hf_transport_relay::ConnectionState;
use tokio::sync::watch;
use tokio::time::{sleep, timeout};

use crate::api::Core;
use crate::service::queue::Claim;
use crate::service::queue::knobs::test_secs;
use crate::state::{self, Store};

/// The shortest time between two greetings to one device, in seconds. What starts to wait for this device
/// after one is looked at again within about as long: the sender's waits start over when it hears it.
const APART: u64 = 3 * 60;

/// How long the relay is waited for: one that hears the greeting asks the relay whether this device is there.
const RELAY_WAIT: Duration = Duration::from_secs(3);

/// How long after a greeting fails the relay's connection may still turn out to have been dead.
const DEAD_WAIT: Duration = Duration::from_secs(10);

/// [`APART`], or in a debug build the seconds in `HF_TEST_GREET_SECS`.
fn apart() -> u64 {
    test_secs("HF_TEST_GREET_SECS").map_or(APART, |secs| secs.as_secs())
}

struct Greeted {
    at: u64,
    /// Whether it came to its end with the relay there; if not, it goes again once the relay is: a stop may
    /// have cut it.
    settled: bool,
}

/// The last greeting to each device, by identity. A stop keeps it: a phone stops at each rest.
#[derive(Default)]
pub(crate) struct Greetings(Mutex<HashMap<String, Greeted>>);

impl Greetings {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Greeted>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether `device` is to be greeted `now`, by the clock on the wall: the other stops in a sleep.
    fn due(&self, device: &str, now: u64, relay_up: bool) -> bool {
        self.lock().get(device).is_none_or(|last| {
            now.checked_sub(last.at).is_none_or(|ago| ago >= apart()) || (!last.settled && relay_up)
        })
    }

    fn put(&self, device: &str, at: u64, settled: bool) {
        self.lock()
            .insert(device.to_owned(), Greeted { at, settled });
    }
}

type Relay = Option<watch::Receiver<ConnectionState>>;

fn up(relay: &Relay) -> bool {
    let up = |relay: &watch::Receiver<_>| *relay.borrow() == ConnectionState::Up;
    relay.as_ref().is_some_and(up)
}

impl Core {
    /// Greets the devices that are due it: at a start, when the relay is back, when the network changes and
    /// after a sleep. A person is due one at every `start`: until each accepted the other, no push tells a
    /// phone what waits, so nothing else would. The greeting is this device's card, which every version takes and `ack`s. One that
    /// does not arrive found nobody there, and is not tried again: that device looks by itself when it
    /// comes back. It never wakes a phone.
    pub(crate) async fn greet(&self, start: bool) {
        let relay = self.relay_state();
        let (Ok(state), Some(relay)) = (self.inner.store.load(), relay) else {
            return;
        };
        let (now, relay_up) = (state::now(), up(&relay));
        let mut sends = self.inner.sends.lock().await;
        for device in state.devices.iter().filter(|d| !d.ended_by_peer) {
            let due = self.inner.greetings.due(&device.identity, now, relay_up);
            if (due || start && !device.is_own())
                && let Some(claim) = self.claim(&format!("card {}", device.identity))
            {
                sends.spawn(
                    self.clone()
                        .greet_one(claim, device.identity.clone(), relay.clone()),
                );
            }
        }
    }

    /// The relay connection of the running round; `None` between rounds.
    fn relay_state(&self) -> Option<Relay> {
        let links = self.inner.links.borrow();
        Some(links.as_ref()?.relay().map(|relay| relay.connection()))
    }

    async fn greet_one(self, claim: Claim, device: String, mut relay: Relay) {
        if let Some(relay) = &mut relay {
            let is_up = relay.wait_for(|now| *now == ConnectionState::Up);
            // Without it the local network may do.
            let _ = timeout(RELAY_WAIT, is_up).await.map(drop);
        }
        let mut settled = up(&relay);
        if let Some(relay) = &mut relay {
            relay.mark_unchanged();
        }
        let greetings = &self.inner.greetings;
        greetings.put(&device, state::now(), false);
        // The relay first: a firewall may keep the direct path out, for seconds, of who can dial us.
        let told = self.clone().tell_card(claim, device.clone(), settled);
        let told = told.await;
        greetings.put(&device, state::now(), settled);
        if settled && !told {
            sleep(DEAD_WAIT).await;
            settled = relay
                .as_ref()
                .is_some_and(|r| !r.has_changed().unwrap_or(true));
            greetings.put(&device, state::now(), settled);
        }
        // Up again by now, it tells of no other change.
        if !settled && self.relay_state().is_some_and(|relay| up(&relay)) {
            self.inner.queue.back.notify_one();
        }
        // It may have been a new card's first try.
        if told {
            self.card_again(device).await;
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn one_device_is_greeted_once_in_a_while_and_again_when_the_relay_was_not_there() {
        let greetings = Greetings::default();
        assert!(greetings.due("a", 1000, true));
        greetings.put("a", 1000, true);
        assert!(!greetings.due("a", 1000 + APART - 1, true));
        assert!(greetings.due("a", 1000 + APART, false));
        assert!(greetings.due("b", 1000, true));
        // The clock was put back.
        assert!(greetings.due("a", 999, true));
        greetings.put("a", 1000, false);
        assert!(!greetings.due("a", 1010, false));
        assert!(greetings.due("a", 1010, true));
    }

    struct Quiet;

    impl crate::api::EventSink for Quiet {
        fn on_event(&self, _: crate::api::Event) {}
    }

    fn core(home: &std::path::Path) -> Core {
        Core::open(crate::api::Options {
            home: home.to_owned(),
            platform: crate::api::Platform::Linux,
            vault: std::sync::Arc::new(crate::vault::FileVault::new(home.join("master.key"))),
            events: std::sync::Arc::new(Quiet),
            inbox: home.join("inbox"),
            surface: std::sync::Arc::new(crate::api::NoSurface),
        })
        .unwrap()
    }

    /// The service never starts, so the card never leaves: the abort is a stop that cuts the greeting.
    #[tokio::test]
    async fn a_greeting_cut_by_a_stop_is_due_again() {
        let tmp = tempfile::TempDir::new().unwrap();
        let core = core(tmp.path());
        let (_up, relay) = watch::channel(ConnectionState::Up);
        let claim = core.claim("card a").unwrap();
        let greet = tokio::spawn(core.clone().greet_one(claim, "a".into(), Some(relay)));
        sleep(Duration::from_millis(200)).await;
        assert!(!greet.is_finished(), "it did not wait to be sent");
        greet.abort();
        let _ = greet.await;
        assert!(core.inner.greetings.due("a", state::now(), true));
    }

    /// Days with nothing to send and a device that is off and is due the folders at each look.
    #[tokio::test(start_paused = true)]
    async fn the_tries_that_ended_are_not_kept() {
        let tmp = tempfile::TempDir::new().unwrap();
        let core = core(tmp.path());
        let mut state = core.inner.store.load().unwrap();
        state.folders_issued = 1;
        state.devices = vec![crate::state::Device::default()];
        core.inner.store.save(&state).unwrap();
        let queue = tokio::spawn(core.clone().keep_sending());
        sleep(Duration::from_hours(48)).await;
        let kept = core.inner.sends.lock().await.len();
        assert!(kept <= 2, "{kept} are kept");
        queue.abort();
    }
}
