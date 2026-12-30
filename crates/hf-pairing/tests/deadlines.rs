//! The clocks of §9.7 with a clock that moves: no step clock before the peer joins, a link answered a day
//! later, and the user's confirmation waiting for the channel.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod common;

use common::{Mem, NOW, by_invite, by_invite_at, inviter_with_fake, local, relay, run, run_at};
use hf_crypto::pairing::Timeouts;
use hf_pairing::{Event, Join, Outcome, PairingSession, Reason, Relation, Rendezvous};
use hf_proto::pairing::PairTransport;

#[test]
fn nothing_is_timed_before_the_peer_joins() {
    // The QR is on the screen and nobody has scanned it. The only deadline is the invite's.
    let (mut s, step) = PairingSession::invite_own(local(0), relay(), NOW).unwrap();
    assert!(step.send.is_empty() && step.events.is_empty());
    assert_eq!(s.deadline(), NOW + 600);
    assert!(s.tick(NOW + 61).events.is_empty());
    assert!(s.tick(NOW + 599).events.is_empty());
    // Once the invite has expired the session is over.
    let step = s.tick(NOW + 601);
    assert!(matches!(step.events[..], [Event::Failed(Reason::Timeout)]));
}

#[test]
fn a_qr_scanned_five_minutes_later_pairs() {
    let (mut i, mut j, mut to_i, mut to_j) =
        by_invite_at(300, local(0), local(1), Relation::Own, None);
    // Nothing failed while the two phones were not both on the channel.
    assert!(i.failed().is_none() && j.failed().is_none());
    run_at(&mut i, &mut j, &mut to_i, &mut to_j, NOW + 300);
    assert!(matches!(
        i.outcome(),
        Some(Outcome::Paired {
            relation: Relation::Own,
            ..
        })
    ));
    assert!(matches!(
        j.outcome(),
        Some(Outcome::Paired {
            relation: Relation::Own,
            ..
        })
    ));
}

#[test]
fn a_link_is_answered_an_hour_later() {
    // A link lives 24 hours and the inviter may be woken by its pair watch (§9.2 rule 6): the person who
    // opens it is not on the channel when it is made.
    let at = 3599;
    let (mut i, mut j, mut to_i, mut to_j) =
        by_invite_at(at, local(0), local(1), Relation::Person, None);
    run_at(&mut i, &mut j, &mut to_i, &mut to_j, NOW + at);
    assert!(matches!(
        i.outcome(),
        Some(Outcome::Paired {
            relation: Relation::Person,
            ..
        })
    ));
    assert!(matches!(
        j.outcome(),
        Some(Outcome::Paired {
            relation: Relation::Person,
            ..
        })
    ));
}

#[test]
fn a_message_past_the_step_clock_is_a_timeout() {
    // `handle` runs the deadline itself, so the outcome does not depend on how often the caller ticks.
    let (mut i, j, mut to_i, _) = by_invite(local(0), local(1), Relation::Own, None);
    let first = to_i.0.pop_front().unwrap();
    let step = i.s.handle(&first, NOW + 61, &mut i.used);
    assert!(step.send.is_empty());
    assert!(matches!(step.events[..], [Event::Failed(Reason::Timeout)]));
    assert!(j.outcome().is_none());
}

#[test]
fn a_message_after_the_handshake_past_the_step_clock_is_a_timeout() {
    // After the handshake the crypto layer accepts messages for the whole channel, so only
    // `handle`'s step clock refuses one that comes 61 s after the last.
    let (mut side, mut fake) = inviter_with_fake(Relation::Person);
    assert!(side.failed().is_none());
    let payload = PairTransport::Payload(Box::new(fake.payload()));
    fake.send(&mut side, &payload, NOW + 61);
    assert_eq!(side.failed(), Some(Reason::Timeout));
    assert!(side.outcome().is_none());
}

#[test]
fn a_confirmation_past_the_channel_clock_is_a_timeout() {
    // `confirm` runs the deadline itself, not only `tick`.
    let (mut side, mut fake) = inviter_with_fake(Relation::Person);
    side.answer = false;
    let payload = PairTransport::Payload(Box::new(fake.payload()));
    fake.send(&mut side, &payload, NOW);
    assert!(matches!(
        side.events.last(),
        Some(Event::NeedConfirm { .. })
    ));
    let t = Timeouts::default();
    let step = side.s.confirm(true, NOW + 1 + t.channel);
    assert!(matches!(step.events[..], [Event::Failed(Reason::Timeout)]));
    assert!(side.outcome().is_none());
}

#[test]
fn the_user_may_take_the_whole_channel_to_decide() {
    let (mut i, mut j, mut to_i, mut to_j) = by_invite(local(0), local(1), Relation::Own, None);
    // The joining side asks its user and nothing else happens until they answer (§9.7).
    j.answer = false;
    run(&mut i, &mut j, &mut to_i, &mut to_j);
    assert!(matches!(j.events.last(), Some(Event::NeedConfirm { .. })));
    assert!(to_i.0.is_empty());
    assert!(j.s.tick(NOW + 61).events.is_empty());
    assert!(j.s.tick(NOW + 599).events.is_empty());
    let t = Timeouts::default();
    let step = j.s.tick(NOW + 1 + t.channel);
    assert!(matches!(step.events[..], [Event::Failed(Reason::Timeout)]));
}

#[test]
fn a_slow_second_confirm_still_pairs() {
    // §9.7: the user's confirmation waits for the channel, also once the other side has confirmed.
    let (mut i, mut j, mut to_i, mut to_j) = by_invite(local(0), local(1), Relation::Person, None);
    i.answer = false;
    run(&mut i, &mut j, &mut to_i, &mut to_j);
    assert!(i.s.tick(NOW + 90).events.is_empty() && j.s.tick(NOW + 90).events.is_empty());
    i.confirm(true, NOW + 90, &mut to_j);
    run_at(&mut i, &mut j, &mut to_i, &mut to_j, NOW + 90);
    assert!(i.outcome().is_some(), "{:?}", i.events);
    assert!(j.outcome().is_some(), "{:?}", j.events);
}

#[test]
fn a_code_waits_for_the_peer_to_join() {
    // With a code, SPAKE2 runs after both are on the channel (§9.3 rule 5): the inviter's first message
    // is not sent when it shows the code.
    let code = hf_pairing::new_code("042").unwrap();
    let (mut s, step) = PairingSession::invite_own(local(0), Rendezvous::Code(code), NOW).unwrap();
    assert!(step.send.is_empty());
    let step = s.peer_joined(NOW + 90, &Mem::default());
    assert_eq!(step.send.len(), 1);
    let (mut j, _) = PairingSession::join(
        local(1),
        Join::Code {
            code: &code.to_string(),
            relation: Relation::Own,
        },
        NOW + 90,
        &mut Mem::default(),
    )
    .unwrap();
    assert_eq!(j.peer_joined(NOW + 90, &Mem::default()).send.len(), 1);
}
