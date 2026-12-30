//! What the pairings keep for a window that was not there.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use hf_core::api::{Event, EventSink, PairFailure, PairingStep};
use homeflight_lib::pairings::Pairings;

struct Nobody;

impl EventSink for Nobody {
    fn on_event(&self, _: Event) {}
}

#[test]
fn an_expired_invitation_stays_with_its_name_until_it_is_put_away() {
    let pairings = Pairings::default();
    let events = pairings.hearing(Arc::new(Nobody));
    pairings.named("p".to_owned(), "Ana".to_owned());
    // Also when a window heard it: the next one is another page.
    let _ = pairings.news();
    let step = PairingStep::Failed(PairFailure::Expired);
    let id = "p".to_owned();
    events.on_event(Event::Pairing { id, step });
    for _ in 0..2 {
        pairings.window_gone();
        let expired = pairings.news().expired;
        assert_eq!(expired, [("p".to_owned(), "Ana".to_owned())]);
    }
    pairings.cancelled("p");
    assert!(pairings.news().expired.is_empty());
}

/// Opened with no window, its question ran out: Home offers to invite again. With a page, that says it.
#[test]
fn an_invitation_opened_with_no_window_and_never_answered_is_kept_to_be_made_again() {
    for (window, reason, kept) in [
        (false, PairFailure::Timeout, 1),
        (false, PairFailure::Refused, 0),
        (true, PairFailure::Timeout, 0),
    ] {
        let pairings = Pairings::default();
        let events = pairings.hearing(Arc::new(Nobody));
        pairings.named("p".to_owned(), "Ana".to_owned());
        if window {
            let _ = pairings.news();
        }
        let asked = PairingStep::Emojis {
            emojis: Default::default(),
            peer_name: "phone".to_owned(),
            platform: 1,
            person: true,
        };
        for step in [asked, PairingStep::Failed(reason)] {
            let id = "p".to_owned();
            events.on_event(Event::Pairing { id, step });
        }
        let news = pairings.news();
        assert!(news.steps.is_empty());
        assert_eq!(news.expired.len(), kept, "{window} {reason:?}");
    }
}
