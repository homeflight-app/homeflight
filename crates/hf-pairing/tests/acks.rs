//! Terminal exchange items and closing the channel (wire.md §9.5 and §9.7).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod common;

use common::{NOW, inviter_with_fake};
use hf_pairing::{Event, Outcome, Reason, Relation};
use hf_proto::pairing::{PairDone, PairTransport};

fn done() -> PairTransport {
    PairTransport::Done(PairDone {
        accepted: true,
        ..PairDone::default()
    })
}

#[test]
fn second_pair_done_is_peer() {
    let (mut side, mut fake) = inviter_with_fake(Relation::Own);
    side.answer = false;
    fake.send(
        &mut side,
        &PairTransport::Payload(Box::new(fake.own_payload())),
        NOW,
    );
    fake.send(&mut side, &done(), NOW);
    assert!(side.outcome().is_none());
    fake.send(&mut side, &done(), NOW);
    assert_eq!(side.failed(), Some(Reason::Peer));
}

#[test]
fn a_closed_channel_before_confirmation_fails() {
    let (mut side, _fake) = inviter_with_fake(Relation::Person);
    let step = side.s.closed(NOW);
    assert!(matches!(step.events[..], [Event::Failed(Reason::Timeout)]));
}

#[test]
fn a_person_relation_needs_both_done() {
    // Each side ends on the other's `pair-done` (§9.5 rule 5).
    let (mut side, mut fake) = inviter_with_fake(Relation::Person);
    fake.send(
        &mut side,
        &PairTransport::Payload(Box::new(fake.payload())),
        NOW,
    );
    assert!(side.outcome().is_none());
    fake.send(&mut side, &done(), NOW);
    assert!(matches!(
        side.outcome(),
        Some(Outcome::Paired {
            relation: Relation::Person,
            ..
        })
    ));
}
