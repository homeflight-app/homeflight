//! Taking an invite up again and the grant of a folder invite (§9.2 rule 4, §9.5 key 4).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod common;

use common::{Mem, NOW, Pipe, Side, local, relay, run};
use hf_pairing::{Event, Join, Outcome, PairingSession, Reason, Relation};
use hf_proto::pairing::{Grant, Invite, PairMsg};

fn joiner(invite: &Invite, now: u64) -> (PairingSession, Mem) {
    let link = invite.to_link();
    let input = Join::Link {
        link: &link,
        from_camera: true,
    };
    let mut used = Mem::default();
    let (s, _) = PairingSession::join(local(1), input, now, &mut used).unwrap();
    (s, used)
}

#[test]
fn a_fresh_invite_is_resumed_and_pairs() {
    let (s, _) = PairingSession::invite_own(local(0), relay(), NOW).unwrap();
    let invite = s.invite_to_show().unwrap().clone();
    let (s, step) =
        PairingSession::resume(local(0), invite.clone(), None, NOW, &Mem::default()).unwrap();
    let mut i = Side::new(s, Mem::default());
    let (j, used) = joiner(&invite, NOW);
    let mut j = Side::new(j, used);
    let (mut to_i, mut to_j) = (Pipe::default(), Pipe::default());
    j.absorb(step, &mut to_i);
    j.joined(NOW, &mut to_i);
    i.joined(NOW, &mut to_j);
    run(&mut i, &mut j, &mut to_i, &mut to_j);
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
fn an_expired_invite_is_not_resumed() {
    let (s, _) = PairingSession::invite_own(local(0), relay(), NOW).unwrap();
    let invite = s.invite_to_show().unwrap().clone();
    let r = PairingSession::resume(local(0), invite, None, NOW + 601, &Mem::default());
    assert_eq!(r.err(), Some(Reason::InviteExpired));
}

#[test]
fn two_sessions_for_one_invite() {
    // Two sessions of one invite answer one message 1 between them (§9.2 rule 4).
    let (s, _) = PairingSession::invite_person(local(0), relay(), None, NOW).unwrap();
    let invite = s.invite_to_show().unwrap().clone();
    let mut first = PairingSession::resume(local(0), invite.clone(), None, NOW, &Mem::default())
        .unwrap()
        .0;
    let mut second = PairingSession::resume(local(0), invite.clone(), None, NOW, &Mem::default())
        .unwrap()
        .0;
    assert!(first.peer_joined(NOW, &Mem::default()).send.is_empty());
    assert!(second.peer_joined(NOW, &Mem::default()).send.is_empty());
    // The joiner's message 1, through its encoding as on the relay.
    let (mut j, _) = joiner(&invite, NOW);
    let mut to = Pipe::default();
    j.peer_joined(NOW, &Mem::default())
        .send_on(&mut to)
        .unwrap();
    let first_message = to.0.pop_front().unwrap();
    let mut used = Mem::default();
    assert_eq!(first.handle(&first_message, NOW, &mut used).send.len(), 1);
    let step = second.handle(&first_message, NOW, &mut used);
    assert!(step.send.is_empty());
    assert!(matches!(
        step.events[..],
        [Event::Failed(Reason::InviteUsed)]
    ));
}

#[test]
fn a_grant_goes_with_a_folder_invite() {
    // `resume` refuses a grant that does not match the invite's kind, and a folder invite without one.
    let (s, _) = PairingSession::invite_person(local(0), relay(), None, NOW).unwrap();
    let plain = s.invite_to_show().unwrap().clone();
    assert_eq!(plain.kind, 2);
    let r = PairingSession::resume(
        local(0),
        plain,
        Some(Grant::default()),
        NOW,
        &Mem::default(),
    );
    assert_eq!(r.err(), Some(Reason::BadInput));
    let (s, _) =
        PairingSession::invite_person(local(0), relay(), Some(Grant::default()), NOW).unwrap();
    let folder = s.invite_to_show().unwrap().clone();
    assert_eq!(folder.kind, 3);
    let r = PairingSession::resume(local(0), folder.clone(), None, NOW, &Mem::default());
    assert_eq!(r.err(), Some(Reason::BadInput));
    let r = PairingSession::resume(
        local(0),
        folder,
        Some(Grant::default()),
        NOW,
        &Mem::default(),
    );
    assert!(r.is_ok());
}

#[test]
fn the_inviter_may_reject() {
    let (mut i, mut j, mut to_i, mut to_j) =
        common::by_invite(local(0), local(1), Relation::Own, None);
    i.accept = false;
    run(&mut i, &mut j, &mut to_i, &mut to_j);
    assert_eq!(i.failed(), Some(Reason::Declined));
    assert_eq!(j.failed(), Some(Reason::PeerDeclined));
    assert!(i.outcome().is_none() && j.outcome().is_none());
}

/// The joiner that keeps `used` opens `invite` and meets its inviter, and both confirm.
fn pairs_with(invite: &Invite, used: Mem) {
    let (s, _) =
        PairingSession::resume(local(0), invite.clone(), None, NOW, &Mem::default()).unwrap();
    let mut i = Side::new(s, Mem::default());
    let mut j = open(invite, used);
    let (mut to_i, mut to_j) = (Pipe::default(), Pipe::default());
    j.joined(NOW, &mut to_i);
    i.joined(NOW, &mut to_j);
    run(&mut i, &mut j, &mut to_i, &mut to_j);
    assert!(
        i.outcome().is_some() && j.outcome().is_some(),
        "{:?}",
        j.events
    );
}

/// The link of `invite` opened on the device that keeps `used`.
fn open(invite: &Invite, mut used: Mem) -> Side {
    let link = invite.to_link();
    let input = Join::Link {
        link: &link,
        from_camera: true,
    };
    let (s, _) = PairingSession::join(local(1), input, NOW, &mut used).unwrap();
    Side::new(s, used)
}

fn link_invite() -> Invite {
    let (s, _) = PairingSession::invite_person(local(0), relay(), None, NOW).unwrap();
    s.invite_to_show().unwrap().clone()
}

#[test]
fn a_joiner_whose_connection_failed_can_try_again() {
    // The channel never opened: the session is dropped with no message sent.
    let invite = link_invite();
    let first = open(&invite, Mem::default());
    pairs_with(&invite, first.used);
}

#[test]
fn a_joiner_alone_on_the_channel_does_not_spend_the_link() {
    // The relay closes a lone participant (§9.3 rule 3).
    let invite = link_invite();
    let mut first = open(&invite, Mem::default());
    let step = first.s.closed(NOW + 600);
    assert!(step.send.is_empty());
    assert!(first.used.0.is_empty());
    pairs_with(&invite, first.used);
}

#[test]
fn a_joiner_whom_nobody_answers_does_not_spend_the_link() {
    // The inviter's computer sleeps and its channel is still open: message 1 goes nowhere.
    let invite = link_invite();
    let mut first = open(&invite, Mem::default());
    let mut lost = Pipe::default();
    first.joined(NOW, &mut lost);
    assert_eq!(lost.0.len(), 1);
    let step = first.s.tick(NOW + 61);
    assert!(matches!(step.events[..], [Event::Failed(Reason::Timeout)]));
    assert!(first.used.0.is_empty());
    pairs_with(&invite, first.used);
}

/// What an inviter that has not used `invite` yet answers to the message 1 `first`.
fn answer(invite: &Invite, first: &PairMsg) -> PairMsg {
    let mut used = Mem::default();
    let made = PairingSession::resume(local(0), invite.clone(), None, NOW, &used);
    let mut i = made.unwrap().0;
    i.peer_joined(NOW, &used);
    i.handle(first, NOW, &mut used).send.remove(0)
}

#[test]
fn a_link_is_never_answered_twice() {
    // The link opened twice, and somebody with it who answers both: one message 3 between them, stored as
    // used before it is handed over. The pictures come from it, so there is one try at them.
    let invite = link_invite();
    let mut first = open(&invite, Mem::default());
    let mut second = open(&invite, Mem::default());
    let mut used = Mem::default();
    let one = first.s.peer_joined(NOW, &used).send.remove(0);
    let two = second.s.peer_joined(NOW, &used).send.remove(0);
    let step = first.s.handle(&answer(&invite, &one), NOW, &mut used);
    assert_eq!(step.send.len(), 1);
    assert!(used.0.contains(&invite.nameplate));
    let step = second.s.handle(&answer(&invite, &two), NOW, &mut used);
    assert!(step.send.is_empty());
    assert!(matches!(
        step.events[..],
        [Event::Failed(Reason::InviteUsed)]
    ));
    let link = invite.to_link();
    let input = Join::Link {
        link: &link,
        from_camera: true,
    };
    let again = PairingSession::join(local(1), input, NOW, &mut used);
    assert_eq!(again.err(), Some(Reason::InviteUsed));
}

/// Both sides up to the question, which `i` answers with `yes`; `j` has not answered.
fn half(yes: bool) -> (Side, Side, Pipe) {
    let (mut i, mut j, mut to_i, mut to_j) =
        common::by_invite(local(0), local(1), Relation::Person, None);
    (i.answer, j.answer) = (false, false);
    run(&mut i, &mut j, &mut to_i, &mut to_j);
    assert!(i.s.unanswered().is_none());
    i.confirm(yes, NOW, &mut to_j);
    (i, j, to_j)
}

#[test]
fn a_yes_without_an_answer_leaves_the_pair_and_a_no_leaves_nothing() {
    let (mut i, ..) = half(true);
    i.s.closed(NOW);
    assert!(i.s.unanswered().is_some());
    let (mut i, ..) = half(false);
    i.s.closed(NOW);
    assert!(i.s.unanswered().is_none());
    // The other one says no.
    let (mut i, mut j, mut to_j) = half(true);
    let mut to_i = Pipe::default();
    j.confirm(false, NOW, &mut to_i);
    run(&mut i, &mut j, &mut to_i, &mut to_j);
    assert_eq!(i.failed(), Some(Reason::PeerDeclined));
    assert!(i.s.unanswered().is_none());
}
