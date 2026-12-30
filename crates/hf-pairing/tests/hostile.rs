//! A peer that holds the psk but does not follow §9.5: every item out of turn or out of place is refused.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod common;

use common::{NOW, card, inviter_with_fake, joiner_with_fake};
use hf_pairing::{Reason, Relation};
use hf_proto::pairing::{Grant, PairDone, PairFragment, PairTransport};

fn done() -> PairTransport {
    PairTransport::Done(PairDone {
        accepted: true,
        ..PairDone::default()
    })
}

#[test]
fn a_second_payload_is_refused() {
    let (mut side, mut fake) = inviter_with_fake(Relation::Person);
    let payload = PairTransport::Payload(Box::new(fake.payload()));
    fake.send(&mut side, &payload, NOW);
    assert!(side.failed().is_none());
    fake.send(&mut side, &payload, NOW);
    assert_eq!(side.failed(), Some(Reason::Peer));
    assert!(side.outcome().is_none());
}

#[test]
fn a_done_before_the_payload_is_refused() {
    let (mut side, mut fake) = inviter_with_fake(Relation::Person);
    fake.send(&mut side, &done(), NOW);
    assert_eq!(side.failed(), Some(Reason::Peer));
}

#[test]
fn unknown_item_type_ends_the_session() {
    let (mut side, mut fake) = joiner_with_fake(Relation::Own, None);
    side.answer = false;
    let payload = PairTransport::Payload(Box::new(fake.own_payload()));
    fake.send(&mut side, &payload, NOW);
    let pieces = PairFragment::split(&[0xa1, 0x01, 0x05]);
    fake.send_pieces(&mut side, &pieces, NOW);
    assert_eq!(side.failed(), Some(Reason::Peer));
    assert!(side.outcome().is_none());
}

#[test]
fn an_item_past_one_mib_is_refused() {
    let (mut side, mut fake) = inviter_with_fake(Relation::Person);
    let pieces: Vec<PairFragment> = (0..17)
        .map(|_| PairFragment {
            last: false,
            bytes: vec![0; 65_000],
        })
        .collect();
    fake.send_pieces(&mut side, &pieces, NOW);
    assert_eq!(side.failed(), Some(Reason::Peer));
}

#[test]
fn a_grant_from_the_joiner_is_refused() {
    let (mut side, mut fake) = inviter_with_fake(Relation::Person);
    let mut payload = fake.payload();
    payload.grant = Some(Grant::default());
    fake.send(&mut side, &PairTransport::Payload(Box::new(payload)), NOW);
    assert_eq!(side.failed(), Some(Reason::Peer));
}

#[test]
fn wrong_binding_is_peer() {
    let (mut side, mut fake) = inviter_with_fake(Relation::Person);
    let mut payload = fake.payload();
    payload.binding = [0; 64];
    fake.send(&mut side, &PairTransport::Payload(Box::new(payload)), NOW);
    assert_eq!(side.failed(), Some(Reason::Peer));
}

#[test]
fn own_card_sent_back_is_peer() {
    let (mut side, mut fake) = inviter_with_fake(Relation::Person);
    let mut payload = fake.payload();
    payload.card = card(0).signed().clone();
    fake.send(&mut side, &PairTransport::Payload(Box::new(payload)), NOW);
    assert_eq!(side.failed(), Some(Reason::Peer));
}

#[test]
fn a_different_relation_id_is_refused() {
    let (mut side, mut fake) = inviter_with_fake(Relation::Person);
    let mut payload = fake.payload();
    payload.relation = [9; 16];
    fake.send(&mut side, &PairTransport::Payload(Box::new(payload)), NOW);
    assert_eq!(side.failed(), Some(Reason::Peer));
}

#[test]
fn a_folder_invite_needs_the_grant() {
    // A kind 3 invite and the grant it carries go together, on the joiner too.
    let (mut side, mut fake) = joiner_with_fake(Relation::Person, Some(Grant::default()));
    fake.send(
        &mut side,
        &PairTransport::Payload(Box::new(fake.payload())),
        NOW,
    );
    assert_eq!(side.failed(), Some(Reason::Peer));
}
