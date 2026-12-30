//! The clock of the retries, which the tests replace.

use std::time::Duration;

pub(super) trait Clock {
    fn now(&self) -> Duration;
    async fn wait(&mut self, wait: Duration);
}

impl Clock for tokio::time::Instant {
    fn now(&self) -> Duration {
        self.elapsed()
    }
    async fn wait(&mut self, wait: Duration) {
        tokio::time::sleep(wait).await;
    }
}
