//! A cached provider token: aged with the monotonic clock, dropped when the provider refuses it, and a
//! pause after a failed fetch. Every method takes the time, so expiry can be tested.

use std::time::{Duration, Instant};

/// One bearer token.
#[derive(Default)]
pub struct Cached {
    value: Option<(String, Instant, Instant)>,
    paused_until: Option<Instant>,
}

impl Cached {
    /// The token, while it is younger than its life.
    #[must_use]
    pub fn get(&self, now: Instant) -> Option<String> {
        self.value
            .as_ref()
            .filter(|(_, _, until)| now < *until)
            .map(|(v, _, _)| v.clone())
    }

    /// Keeps `value`, made at `now`, for `life`.
    pub fn put(&mut self, value: String, now: Instant, life: Duration) {
        self.value = Some((value, now, now + life));
        self.paused_until = None;
    }

    /// The provider refused the token (`401`/`403`): drop it if it is at least `min_age` old, so that the next
    /// push makes a new one.
    pub fn refused(&mut self, now: Instant, min_age: Duration) {
        if self
            .value
            .as_ref()
            .is_some_and(|(_, made, _)| now.saturating_duration_since(*made) >= min_age)
        {
            self.value = None;
        }
    }

    /// A fetch failed: no new fetch for `pause`.
    pub fn failed(&mut self, now: Instant, pause: Duration) {
        self.paused_until = Some(now + pause);
    }

    /// Whether fetching is paused.
    #[must_use]
    pub fn paused(&self, now: Instant) -> bool {
        self.paused_until.is_some_and(|until| now < until)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: Duration = Duration::from_mins(1);

    #[test]
    fn expires_by_the_monotonic_clock_and_is_dropped_on_refusal_only_when_old_enough() {
        let t0 = Instant::now();
        let mut c = Cached::default();
        c.put("a".into(), t0, 40 * MIN);
        assert_eq!(c.get(t0 + 39 * MIN).as_deref(), Some("a"));
        assert_eq!(c.get(t0 + 40 * MIN), None, "renewed after its life");
        c.refused(t0 + 5 * MIN, 20 * MIN);
        assert!(
            c.get(t0 + 6 * MIN).is_some(),
            "APNs: not renewed within 20 minutes"
        );
        c.refused(t0 + 21 * MIN, 20 * MIN);
        assert_eq!(
            c.get(t0 + 21 * MIN),
            None,
            "dropped on 403 when 20 minutes old"
        );
        c.put("b".into(), t0, MIN);
        c.refused(t0, Duration::ZERO);
        assert_eq!(c.get(t0), None, "FCM: dropped on 401 at once");
    }

    #[test]
    fn a_failed_fetch_pauses_fetching() {
        let t0 = Instant::now();
        let mut c = Cached::default();
        c.failed(t0, Duration::from_secs(5));
        assert!(c.paused(t0 + Duration::from_secs(4)));
        assert!(!c.paused(t0 + Duration::from_secs(5)));
    }
}
