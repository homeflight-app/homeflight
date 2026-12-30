//! The relay every new device registers with, tried until it answers.

use std::sync::atomic::Ordering;
use std::time::Duration;

use hf_core::api::RelayConfig;

use crate::commands::CommandError;
use crate::state::AppState;

/// The relay a new device registers with.
///
/// The origin is signed in handshakes and kept on every device. To change it, change it too in `hf-core`'s
/// `service/address.rs`, which takes the devices there from the one of before.
pub const DEFAULT_RELAY: &str = "https://relay.homeflight.app";

/// How long one try takes at most: a firewall may answer nothing at all.
const TRY: Duration = Duration::from_secs(15);
/// How long all of a change of relay takes at most, with the try of the usual one that it may wait for: an
/// invitation waits for it.
const CHANGE: Duration = Duration::from_secs(30);
/// The wait after the first try that fails, and the longest.
const FIRST: Duration = Duration::from_secs(2);
const LAST: Duration = Duration::from_mins(2);

/// [`DEFAULT_RELAY`], as the engine takes it.
#[must_use]
pub fn default_relay() -> RelayConfig {
    RelayConfig {
        url: DEFAULT_RELAY.to_owned(),
        dev: false,
        pin_cert: None,
        iroh_relay: None,
        iroh_pin_cert: None,
    }
}

async fn within<T>(limit: Duration, what: impl Future<Output = T>) -> Result<T, CommandError> {
    let done = tokio::time::timeout(limit, what).await;
    done.map_err(|late| CommandError {
        code: "offline",
        message: late.to_string(),
    })
}

impl AppState {
    /// Registers the usual relay when the device has none.
    ///
    /// # Errors
    /// `offline` when the relay cannot be reached; those of `Core::set_relay`.
    pub async fn need_relay(&self) -> Result<(), CommandError> {
        let core = self.held().await?;
        // One at a time: a relay the user gives meanwhile is not replaced by the usual one.
        let _one = self.registering.lock().await;
        if core.device().relay_url.is_some() {
            return Ok(());
        }
        Ok(within(TRY, Box::pin(core.set_relay(self.relay.clone()))).await??)
    }

    /// Changes to `relay`; what does not end in time changes nothing.
    ///
    /// # Errors
    /// `offline` when it takes too long; those of `Core::set_relay`.
    pub async fn change_relay(&self, relay: RelayConfig) -> Result<(), CommandError> {
        let change = Box::pin(async {
            let core = self.held().await?;
            let _one = self.registering.lock().await;
            Ok(core.set_relay(relay).await?)
        });
        within(CHANGE, change).await?
    }

    /// Tries [`AppState::need_relay`] until it works: after a wait that grows, and at once when the
    /// network changes or the computer wakes.
    pub async fn keep_registering(&self) {
        let mut wait = FIRST;
        while !self.closed.load(Ordering::SeqCst) {
            // Not the engine: it could not be opened with another inbox while this waits.
            let looks = self.core().map(|core| core.looks()).unwrap_or_default();
            // Made here, it also hears what happens during the try.
            let looked = looks.notified();
            if self.need_relay().await.is_ok() {
                return;
            }
            tokio::select! {
                () = tokio::time::sleep(wait) => wait = (wait * 2).min(LAST),
                () = looked => wait = FIRST,
            }
        }
    }
}
