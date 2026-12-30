//! Reconnect waits: doubling with jitter.

use std::time::Duration;

/// The wait before the next reconnect.
pub(crate) struct Backoff {
    min: Duration,
    max: Duration,
    next: Duration,
}

impl Backoff {
    pub(crate) fn new(min: Duration, max: Duration) -> Self {
        Backoff {
            min,
            max: max.max(min),
            next: min,
        }
    }

    /// A good connection happened: start again from the minimum.
    pub(crate) fn reset(&mut self) {
        self.next = self.min;
    }

    /// The longest the next wait can be.
    pub(crate) fn step(&self) -> Duration {
        self.next
    }

    /// The next wait: between half and all of the current step, which then doubles.
    pub(crate) fn wait(&mut self) -> Duration {
        let step = self.next;
        self.next = (step * 2).min(self.max);
        step / 2 + part(step / 2)
    }
}

/// A random part of `whole`.
pub(crate) fn part(whole: Duration) -> Duration {
    let mut bytes = [0u8; 2];
    _ = getrandom::fill(&mut bytes);
    whole * u32::from(u16::from_be_bytes(bytes)) / u32::from(u16::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_doubles_up_to_the_cap_with_jitter_inside_the_step() {
        let mut b = Backoff::new(Duration::from_millis(100), Duration::from_millis(400));
        let steps = [100, 200, 400, 400];
        for s in steps {
            let w = b.wait().as_millis();
            assert!(w >= s / 2 && w <= s, "{w} vs {s}");
        }
        b.reset();
        assert!(b.wait().as_millis() <= 100);
    }
}
