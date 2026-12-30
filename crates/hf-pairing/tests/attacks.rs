//! Failures: a wrong code, a reused, expired or misopened invite, someone in the middle, and the user
//! rejecting the emojis (wire.md §9.2 to §9.6).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod common;

use common::{Mem, NOW, Pipe, Side, by_code, by_invite, local, run};
use hf_crypto::pairing::{Inviter, Joiner, Timeouts};
use hf_pairing::{Event, Join, PairingSession, Reason, Relation, Rendezvous};
use hf_proto::pairing::{Invite, PairMsg};

#[test]
fn wrong_code_fails_with_one_attempt() {
    let code = hf_pairing::new_code("042").unwrap().to_string();
    let last = code.chars().last().unwrap().to_digit(10).unwrap();
    let wrong = format!("{}{}", &code[..code.len() - 1], (last + 1) % 10);
    let (mut i, mut j, mut to_i, mut to_j) = by_code(
        local(0),
        local(1),
        (Relation::Own, Relation::Own),
        Some(&wrong),
    );
    run(&mut i, &mut j, &mut to_i, &mut to_j);
    // The inviter fails at message 3; the joiner hears nothing and times out (§9.3 rule 5).
    assert_eq!(i.failed(), Some(Reason::Handshake));
    assert!(j.failed().is_none() && j.emojis().is_none() && i.emojis().is_none());
    assert!(j.s.tick(NOW + 60).events.is_empty());
    let step = j.s.tick(NOW + 61);
    assert!(matches!(step.events[..], [Event::Failed(Reason::Timeout)]));
    // Over for good: nothing more is answered.
    let mut used = Mem::default();
    assert!(
        i.s.handle(&PairMsg::Spake2([0; 33]), NOW, &mut used)
            .events
            .is_empty()
    );
    assert!(i.s.tick(NOW + 1000).events.is_empty());
}

/// Hands a step's messages to `to`, as the relay would.
fn deliver(to: &mut Side, step: hf_pairing::Step) {
    let mut pipe = Pipe::default();
    step.send_on(&mut pipe).unwrap();
    while let Some(m) = pipe.0.pop_front() {
        let step = to.s.handle(&m, NOW, &mut to.used);
        let mut sink = Pipe::default();
        to.absorb(step, &mut sink);
    }
}

#[test]
fn a_rejection_after_the_peers_done_leaves_no_outcome() {
    // The joiner accepted and said so; the inviter rejects afterwards (§9.5 rule 5).
    let (mut i, mut j, mut to_i, mut to_j) = by_invite(local(0), local(1), Relation::Own, None);
    i.answer = false;
    run(&mut i, &mut j, &mut to_i, &mut to_j);
    assert!(
        i.outcome().is_none()
            && i.events
                .iter()
                .any(|e| matches!(e, Event::NeedConfirm { .. }))
    );
    let step = i.s.confirm(false, NOW);
    assert!(matches!(step.events[..], [Event::Failed(Reason::Declined)]));
    deliver(&mut j, step);
    assert_eq!(j.failed(), Some(Reason::PeerDeclined));
    assert!(i.outcome().is_none() && j.outcome().is_none());
}

#[test]
fn used_invite_is_refused() {
    let (mut i, mut j, mut to_i, mut to_j) = by_invite(local(0), local(1), Relation::Person, None);
    let invite = i.s.invite_to_show().cloned().unwrap();
    run(&mut i, &mut j, &mut to_i, &mut to_j);
    assert!(i.outcome().is_some());
    assert!(i.used.0.contains(&invite.nameplate));
    // The inviter does not start another session for it, also after a restart (§9.2 rule 4).
    let again = PairingSession::resume(local(0), invite.clone(), None, NOW, &i.used);
    assert_eq!(again.err(), Some(Reason::InviteUsed));
    // The joiner answers once per invite.
    let link = invite.to_link();
    let input = Join::Link {
        link: &link,
        from_camera: true,
    };
    let again = PairingSession::join(local(1), input, NOW, &mut j.used);
    assert_eq!(again.err(), Some(Reason::InviteUsed));
}

#[test]
fn second_joiner_gets_no_answer() {
    // Two joiners with the same link: the inviter answers the first message 1 only.
    let (mut i, _, mut to_i, _) = by_invite(local(0), local(1), Relation::Person, None);
    let link = i.s.invite_to_show().unwrap().to_link();
    let input = Join::Link {
        link: &link,
        from_camera: true,
    };
    let (mut second, _) = PairingSession::join(local(2), input, NOW, &mut Mem::default()).unwrap();
    let second_first = second.peer_joined(NOW, &Mem::default()).send;
    let first = to_i.0.pop_front().unwrap();
    assert_eq!(i.s.handle(&first, NOW, &mut i.used).send.len(), 1);
    let step = i.s.handle(&second_first[0], NOW, &mut i.used);
    assert!(step.send.is_empty());
    assert!(matches!(
        step.events[..],
        [Event::Failed(Reason::Handshake)]
    ));
}

#[test]
fn own_invite_from_a_link_and_expired_invites_are_refused() {
    let (s, _) = PairingSession::invite_own(local(0), common::relay(), NOW).unwrap();
    let link = s.invite_to_show().unwrap().to_link();
    let join = |from_camera, now| {
        let input = Join::Link {
            link: &link,
            from_camera,
        };
        PairingSession::join(local(1), input, now, &mut Mem::default()).err()
    };
    assert_eq!(join(false, NOW), Some(Reason::ScanFromApp));
    assert_eq!(join(true, NOW + 601), Some(Reason::InviteExpired));
    assert_eq!(join(true, NOW + 600), None);
    let bad = PairingSession::join(
        local(1),
        Join::Code {
            code: "12 345",
            relation: Relation::Own,
        },
        NOW,
        &mut Mem::default(),
    );
    assert_eq!(bad.err(), Some(Reason::BadInput));
}

#[test]
fn declined_gives_declined_and_peer_declined() {
    let (mut i, mut j, mut to_i, mut to_j) = by_invite(local(0), local(1), Relation::Own, None);
    j.accept = false;
    run(&mut i, &mut j, &mut to_i, &mut to_j);
    assert_eq!(j.failed(), Some(Reason::Declined));
    assert_eq!(i.failed(), Some(Reason::PeerDeclined));
    assert!(i.outcome().is_none() && j.outcome().is_none());
    // A declined pairing produces no outcome.
    assert!(!i.events.iter().any(|e| matches!(e, Event::Done(_))));
}

/// Relays one message through the attacker's two sessions.
fn hop(c: &mut impl FnMut(&PairMsg) -> Option<PairMsg>, from: &mut Pipe) -> Option<PairMsg> {
    c(&from.0.pop_front()?)
}

#[test]
fn someone_in_the_middle_with_the_psk() {
    // The attacker holds the invite: it runs one session with each side. Each side's emojis come from
    // its own `h`, so they differ (§9.6), and the inviter's binding does not verify on the joiner.
    let (mut i, mut j, mut to_i, mut to_j) = by_invite(local(0), local(1), Relation::Person, None);
    let invite: Invite = i.s.invite_to_show().cloned().unwrap();
    let t = Timeouts::default();
    let mut toward_j = Inviter::with_invite(&invite, false, NOW, t).unwrap();
    let (mut toward_i, first) = Joiner::with_invite(&invite, NOW, t).unwrap();
    // Joiner side: message 1 to the attacker, message 2 back, message 3 in.
    let m2 = hop(&mut |m| toward_j.handle(m, NOW).unwrap(), &mut to_i).unwrap();
    let step = j.s.handle(&m2, NOW, &mut Mem::default());
    j.absorb(step, &mut to_i);
    assert!(hop(&mut |m| toward_j.handle(m, NOW).unwrap(), &mut to_i).is_none());
    // Inviter side: the attacker's message 1, then its message 3.
    let step = i.s.handle(&first, NOW, &mut Mem::default());
    i.absorb(step, &mut to_j);
    let m3 = hop(&mut |m| toward_i.handle(m, NOW).unwrap(), &mut to_j).unwrap();
    let step = i.s.handle(&m3, NOW, &mut Mem::default());
    i.absorb(step, &mut to_j);
    // The inviter's payload, decrypted and encrypted again for the joiner.
    let mut forward = |m: &PairMsg| {
        let plain = toward_i.decrypt(m, NOW).unwrap();
        Some(toward_j.encrypt(&plain, NOW).unwrap())
    };
    let payload = hop(&mut forward, &mut to_j).unwrap();
    let step = j.s.handle(&payload, NOW, &mut Mem::default());
    j.absorb(step, &mut to_i);
    assert_ne!(i.emojis().unwrap(), j.emojis().unwrap());
    assert_eq!(j.emojis(), toward_j.emojis());
    assert_eq!(j.failed(), Some(Reason::Peer));
    assert!(i.outcome().is_none() && j.outcome().is_none());
}

#[test]
fn grant_with_a_code_is_refused() {
    let code = hf_pairing::new_code("007").unwrap();
    let grant = hf_proto::pairing::Grant::default();
    let r = PairingSession::invite_person(local(0), Rendezvous::Code(code), Some(grant), NOW);
    assert_eq!(r.err(), Some(Reason::BadInput));
}
