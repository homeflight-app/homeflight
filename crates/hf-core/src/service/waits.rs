//! When what one device has to be told is tried again: at most once in a wait that doubles, as the device may
//! be off for weeks.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use crate::api::Core;
use crate::service::links::Links;
use crate::service::queue::knobs::{first_wait, tried};

/// The longest wait between two tries.
const WAIT_MAX: u64 = 3600;

/// When each thing was last tried and the wait after it, in memory only: each start tries at once.
#[derive(Default)]
pub(crate) struct Waits(Mutex<HashMap<String, (u64, u64)>>);

impl Waits {
    /// Takes the turn to try `what` at `now`. One just `heard` waits no longer than the first time.
    pub(crate) fn take(&self, what: &str, heard: bool, now: u64) -> bool {
        let first = first_wait().as_secs();
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let next = match all.get(what) {
            // The clock may have been moved back.
            Some((at, wait)) if now.abs_diff(*at) < if heard { first } else { *wait } => {
                return false;
            }
            Some((_, wait)) if !heard => (wait * 2).min(WAIT_MAX),
            _ => first,
        };
        all.insert(what.to_owned(), (now, next));
        tried(what);
        true
    }

    /// Has `what`, or every thing of the kind `what` names alone, tried at the next look: the last try did
    /// not count.
    pub(crate) fn forget(&self, what: &str) {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        all.retain(|known, _| !known.starts_with(what));
    }

    pub(crate) fn clear(&self) {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        all.clear();
    }
}

impl Core {
    /// Whether the connections are no longer those of `round`: what failed over them says nothing of the device.
    pub(crate) fn other_round(&self, round: Option<&Arc<Links>>) -> bool {
        let now = self.inner.links.borrow();
        !matches!((now.as_ref(), round), (Some(now), Some(round)) if Arc::ptr_eq(now, round))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wait_doubles_up_to_an_hour_and_one_heard_is_tried_sooner() {
        let waits = Waits::default();
        let mut tries = Vec::new();
        for at in (0..4 * 3600).step_by(10) {
            if waits.take("a", false, 1_000_000 + at) {
                tries.push(at);
            }
        }
        let expected = [0, 30, 90, 210, 450, 930, 1890, 3810, 7410, 11010];
        assert_eq!(tries, expected);
        assert!(waits.take("b", false, 1_000_000));
        assert!(waits.take("a", true, 1_000_000 + 11_040));
        assert!(!waits.take("a", true, 1_000_000 + 11_069));
        assert!(!waits.take("a", false, 1_000_000 + 11_069));
        assert!(waits.take("a", false, 1_000_000 + 11_070));
        waits.clear();
        assert!(waits.take("a", false, 1_000_000 + 11_070));
    }

    #[test]
    fn a_kind_is_forgotten_whole_and_the_others_wait_on() {
        let waits = Waits::default();
        for what in ["pair 01", "pair 02", "revoked 01"] {
            assert!(waits.take(what, false, 1_000_000));
        }
        waits.forget("pair ");
        assert!(waits.take("pair 01", false, 1_000_001));
        assert!(waits.take("pair 02", false, 1_000_001));
        assert!(!waits.take("revoked 01", false, 1_000_001));
        waits.forget("pair 01");
        assert!(waits.take("pair 01", false, 1_000_002));
        assert!(!waits.take("pair 02", false, 1_000_002));
    }
}
