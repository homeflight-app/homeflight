//! How long the queue waits between looks, and how long a push may go without progress.

use std::fs::OpenOptions;
use std::future::Future;
use std::io::Write;
use std::time::Duration;

use hf_transport_relay::ANSWER_FACTOR;
use tokio::sync::watch;

use crate::links::ALL_LEFT;

/// The first wait between two looks at the queue; it doubles while nothing changes.
const WAIT_MIN: Duration = Duration::from_secs(30);

/// How long a push may go without a byte leaving or a state told before it is stopped.
const STALL: Duration = Duration::from_mins(2);

/// `WAIT_MIN`, or in a debug build the seconds in `HF_TEST_QUEUE_SECS`.
pub(crate) fn first_wait() -> Duration {
    test_secs("HF_TEST_QUEUE_SECS").unwrap_or(WAIT_MIN)
}

/// The wait of a desktop before it registers person tokens, or in a debug build the seconds in
/// `HF_TEST_GATE_SECS`.
pub(crate) fn compare_wait() -> Duration {
    let wait = Duration::from_secs(hf_identity::STARTUP_COMPARE);
    test_secs("HF_TEST_GATE_SECS").unwrap_or(wait)
}

/// [`STALL`], or in a debug build the seconds in `HF_TEST_STALL_SECS`.
pub(super) fn stall_limit() -> Duration {
    test_secs("HF_TEST_STALL_SECS").unwrap_or(STALL)
}

/// How long a push may go without a byte leaving before its send stops being told as on its way. A slow
/// network lets some go more often.
pub(super) fn still_limit() -> Duration {
    stall_limit() / 4
}

/// The wait for an `ack` a debug build takes from `HF_TEST_ACK_SECS`.
pub(crate) fn ack_wait() -> Option<Duration> {
    test_secs("HF_TEST_ACK_SECS")
}

/// The seconds a test set in `name`; always `None` in a release build.
pub(crate) fn test_secs(name: &str) -> Option<Duration> {
    if !cfg!(debug_assertions) {
        return None;
    }
    let secs = std::env::var(name).ok()?.parse().ok()?;
    Some(Duration::from_secs(secs))
}

/// In a debug build, adds a line for this try at the send `id`, or at what is to be told, to the file in `HF_TEST_TRIES`.
pub(crate) fn tried(id: &str) {
    if cfg!(debug_assertions)
        && let Some(path) = std::env::var_os("HF_TEST_TRIES")
        && let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path)
    {
        let _ = writeln!(file, "{id}");
    }
}

/// What `push` ends with, or `None` when `moved` is silent for `limit` first, or for [`ANSWER_FACTOR`]
/// times that while it says [`ALL_LEFT`].
pub(super) async fn unstalled<T>(
    push: impl Future<Output = T>,
    mut moved: watch::Receiver<u64>,
    limit: Duration,
) -> Option<T> {
    tokio::pin!(push);
    loop {
        let waiting = *moved.borrow() == ALL_LEFT;
        let factor = if waiting { ANSWER_FACTOR } else { 1 };
        tokio::select! {
            done = &mut push => return Some(done),
            next = tokio::time::timeout(limit * factor, moved.changed()) => {
                if next.is_err() {
                    return None;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::future::pending;

    use tokio::time::{Instant, sleep};

    use super::*;

    const LIMIT: Duration = Duration::from_secs(10);

    #[tokio::test(start_paused = true)]
    async fn a_count_has_the_limit_and_all_left_has_longer() {
        let moved = watch::Sender::new(5);
        let cut = unstalled(sleep(LIMIT * 2), moved.subscribe(), LIMIT).await;
        assert!(cut.is_none());
        moved.send_replace(ALL_LEFT);
        let answered = unstalled(sleep(LIMIT * 2), moved.subscribe(), LIMIT).await;
        assert!(answered.is_some());
        let start = Instant::now();
        let cut = unstalled(pending::<()>(), moved.subscribe(), LIMIT).await;
        assert!(cut.is_none());
        assert_eq!(start.elapsed(), LIMIT * ANSWER_FACTOR);
    }

    #[tokio::test(start_paused = true)]
    async fn a_count_after_all_left_has_the_limit_again() {
        let moved = watch::Sender::new(0);
        let push = async {
            moved.send_replace(ALL_LEFT);
            sleep(LIMIT * 2).await;
            moved.send_replace(5);
            pending::<()>().await;
        };
        let start = Instant::now();
        let cut = unstalled(push, moved.subscribe(), LIMIT).await;
        assert!(cut.is_none());
        assert_eq!(start.elapsed(), LIMIT * 3);
    }

    #[tokio::test(start_paused = true)]
    async fn a_count_put_back_untold_does_not_start_the_limit_again() {
        let moved = watch::Sender::new(0);
        let push = async {
            sleep(LIMIT / 2).await;
            moved.send_if_modified(|told| {
                *told = 5;
                false
            });
            pending::<()>().await;
        };
        let start = Instant::now();
        let cut = unstalled(push, moved.subscribe(), LIMIT).await;
        assert!(cut.is_none());
        assert_eq!(start.elapsed(), LIMIT);
    }
}
