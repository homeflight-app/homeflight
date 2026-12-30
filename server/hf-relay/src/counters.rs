//! Aggregated byte counters by path (§8.15 rule 2), without identifiers.

use std::sync::atomic::{AtomicU64, Ordering};

/// Bytes forwarded by the relay: the pipe and the control and pairing frames.
#[derive(Default)]
pub struct Counters {
    pipe: AtomicU64,
    control: AtomicU64,
}

impl Counters {
    /// Adds `bytes` forwarded on the pipe.
    pub fn add_pipe(&self, bytes: u64) {
        self.pipe.fetch_add(bytes, Ordering::Relaxed);
    }

    /// Adds `bytes` of control and pairing frames.
    pub fn add_control(&self, bytes: u64) {
        self.control.fetch_add(bytes, Ordering::Relaxed);
    }

    /// The hourly line, resetting both counters. No mailbox, token or address appears in it.
    #[must_use]
    pub fn take_line(&self) -> String {
        format_line(
            self.pipe.swap(0, Ordering::Relaxed),
            self.control.swap(0, Ordering::Relaxed),
        )
    }
}

/// The line the relay prints once an hour.
#[must_use]
pub fn format_line(pipe_bytes: u64, control_bytes: u64) -> String {
    format!("counters pipe_bytes={pipe_bytes} control_bytes={control_bytes}")
}
