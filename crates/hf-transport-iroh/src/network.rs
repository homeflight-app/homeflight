//! The computer's network: when it changes, for what iroh does not keep up by itself.

use iroh::Watcher;
use netwatch::interfaces::State;
use netwatch::netmon::Monitor;

/// Tells of the changes that can break a connection: another network, address or route. An Android app is not
/// told by the system, so there it never does.
pub struct Network {
    monitor: Monitor,
    last: State,
}

impl Network {
    /// `None` when the system does not let it watch.
    pub async fn watch() -> Option<Self> {
        let monitor = Monitor::new().await.ok()?;
        let last = monitor.interface_state().get();
        Some(Network { monitor, last })
    }

    /// Waits for the next change; for ever once there is nothing to watch.
    pub async fn changed(&mut self) {
        let mut states = self.monitor.interface_state();
        let mut now = states.get();
        while !now.is_major_change(&self.last) {
            let Ok(next) = states.updated().await else {
                return std::future::pending().await;
            };
            now = next;
        }
        self.last = now;
    }
}
