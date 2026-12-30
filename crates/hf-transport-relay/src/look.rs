//! "Look now": whether a connection that seems up still is, and when the next try may be, once the app comes to
//! the front, the computer wakes or the network changes.

use std::time::Duration;

use tokio::time::{Instant, sleep_until};

use crate::backoff::{Backoff, part};
use crate::core::{Core, lock};
use crate::error::ClientError;

/// After a nudge, how long the relay may take to answer the ping, or one step of a try's handshake to end.
pub(crate) const ANSWER: Duration = Duration::from_secs(5);
/// The least time between two pings.
const PING_GAP: Duration = Duration::from_secs(1);
/// What our ping says. Only its own `pong` answers it: what waited in the socket while the process slept
/// says nothing of now.
pub(crate) const PING: &[u8] = b"look";

/// The ping of a nudge; one at a time.
#[derive(Clone, Copy)]
pub(crate) enum Probe {
    /// None on its way, and when the last one left.
    Idle(Option<Instant>),
    /// To send at this moment.
    Due(Instant),
    /// Sent at this moment, and not answered.
    Sent(Instant),
}

impl Probe {
    pub(crate) fn look(&mut self) {
        if let Probe::Idle(last) = *self {
            let now = Instant::now();
            *self = Probe::Due(last.map_or(now, |last| now.max(last + PING_GAP)));
        }
    }

    pub(crate) fn answered(&mut self) {
        if let Probe::Sent(at) = *self {
            *self = Probe::Idle(Some(at));
        }
    }

    /// Ends when there is something to do: send the ping, or give the connection up.
    pub(crate) async fn due(self) {
        match self {
            Probe::Idle(_) => std::future::pending().await,
            Probe::Due(at) => sleep_until(at).await,
            Probe::Sent(at) => sleep_until(at + ANSWER).await,
        }
    }
}

/// When the tries are.
pub(crate) struct Pace {
    backoff: Backoff,
    /// The least time between the starts of two tries.
    gap: Duration,
    max: Duration,
    tried: Option<Instant>,
    /// The relay's last answer was "too many": no nudge brings the next try before this, or makes the waits short.
    held: Option<Instant>,
    /// The next try waits for nothing.
    pub(crate) at_once: bool,
    /// A nudge came during the try: when that one fails, the next is as after a nudge.
    pub(crate) nudged: bool,
}

impl Pace {
    pub(crate) fn new(min: Duration, max: Duration) -> Self {
        Pace {
            backoff: Backoff::new(min, max),
            gap: min,
            max: max.max(min),
            tried: None,
            held: None,
            at_once: false,
            nudged: false,
        }
    }

    pub(crate) fn connected(&mut self) {
        self.backoff.reset();
        self.held = None;
        self.nudged = false;
    }

    /// When the next try is, if nobody nudges.
    pub(crate) fn next(&mut self) -> Instant {
        let now = Instant::now();
        let nudged = std::mem::take(&mut self.nudged);
        if std::mem::take(&mut self.at_once) {
            return now;
        }
        if nudged && self.held.is_none() {
            return self.look();
        }
        let at = now + self.backoff.wait();
        self.held.map_or(at, |h| if nudged { h } else { h.max(at) })
    }

    /// When a nudge brings it; the waits start again from the shortest, but not for a relay that says "too many".
    pub(crate) fn look(&mut self) -> Instant {
        let now = Instant::now();
        if let Some(held) = self.held {
            return held.max(now);
        }
        self.backoff.reset();
        self.tried.map_or(now, |tried| now.max(tried + self.gap))
    }

    pub(crate) fn trying(&mut self) {
        self.tried = Some(Instant::now());
    }

    pub(crate) fn failed(&mut self, error: &ClientError) {
        let asked = match error {
            ClientError::Relay {
                code: hf_proto::Error::RateLimited,
                retry_after,
                ..
            } => retry_after.map(Duration::from_secs),
            ClientError::Status(429 | 503) => None,
            _ => return self.held = None,
        };
        let wait = asked.unwrap_or(self.backoff.step());
        let wait = wait.min(self.max);
        // Not all the clients it refused at the same moment come back at the same moment.
        self.held = Some(Instant::now() + wait + part(wait / 2));
    }
}

/// Ends when one step of a try has taken [`ANSWER`] since it began, or since `nudged` when that was later: a
/// slow line gets that long whatever the nudges. Never once its proof of work began, which would be lost.
pub(crate) async fn hung(core: &Core, nudged: Instant) {
    loop {
        let step = *lock(&core.step);
        let Some(at) = step else {
            return std::future::pending().await;
        };
        sleep_until(at.max(nudged) + ANSWER).await;
        if *lock(&core.step) == step {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_relay_asks_is_waited_and_not_in_step() {
        let asked = Duration::from_secs(10);
        let no = ClientError::Relay {
            code: hf_proto::Error::RateLimited,
            retry_after: Some(asked.as_secs()),
            quota: None,
        };
        let waits: Vec<_> = (0..8)
            .map(|_| {
                let mut pace = Pace::new(Duration::from_secs(1), Duration::from_mins(1));
                let now = Instant::now();
                pace.failed(&no);
                let at = pace.look();
                assert_eq!(at, pace.next());
                at - now
            })
            .collect();
        assert!(waits.iter().all(|w| (asked..=asked * 8 / 5).contains(w)));
        assert!(
            waits.iter().any(|w| w.abs_diff(waits[0]) > asked / 100),
            "{waits:?}"
        );
    }

    /// The waits given to a relay that says "too many" five times, with `nudge` called at each try.
    fn waits(nudge: impl Fn(&mut Pace)) -> Vec<Duration> {
        let mut pace = Pace::new(Duration::from_millis(4), Duration::from_mins(1));
        let mut waits = Vec::new();
        for _ in 0..5 {
            nudge(&mut pace);
            pace.failed(&ClientError::Status(429));
            let now = Instant::now();
            let next = pace.next();
            waits.push(next - now);
            std::thread::sleep(next - now + Duration::from_millis(1));
        }
        waits
    }

    /// Whether they are at least 4 ms, 8 ms, 16 ms... less what went by before the look at the clock.
    fn grow(waits: &[Duration]) -> bool {
        let steps = (0..).map(|n| Duration::from_millis(4 << n) * 3 / 4);
        waits.iter().zip(steps).all(|(w, least)| *w >= least)
    }

    #[test]
    fn a_nudge_as_the_wait_ends_does_not_shorten_the_next_ones() {
        let waits = waits(|pace| _ = pace.look());
        assert!(grow(&waits), "{waits:?}");
    }

    #[test]
    fn a_nudge_during_a_try_that_is_too_many_does_not_shorten_the_next_waits() {
        let waits = waits(|pace| pace.nudged = true);
        assert!(grow(&waits), "{waits:?}");
    }
}
