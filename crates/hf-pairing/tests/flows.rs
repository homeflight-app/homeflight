//! The four flows end to end (QR or link and code, own device and person) and a folder grant
//! (wire.md §9.2 to §9.5).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod common;

use common::{NOW, Side, by_code, by_invite, card, local, run};
use hf_pairing::{Outcome, Reason, Relation};
use hf_proto::pairing::Grant;

fn check_pair(i: &Side, j: &Side, relation: Relation) {
    assert_eq!(i.emojis().unwrap(), j.emojis().unwrap());
    let (
        Some(Outcome::Paired {
            peer: pi,
            relation: ri,
            grant: None,
        }),
        Some(Outcome::Paired {
            peer: pj,
            relation: rj,
            ..
        }),
    ) = (i.outcome(), j.outcome())
    else {
        panic!("{:?} {:?}", i.events, j.events)
    };
    assert_eq!((*ri, *rj), (relation, relation));
    assert_eq!(pi.relation, pj.relation);
    assert_eq!(
        (pi.card.identity, pj.card.identity),
        (card(1).identity, card(0).identity)
    );
    assert_eq!((pi.send_token, pj.send_token), ([1; 16], [0; 16]));
}

#[test]
fn own_pairing_reaches_paired_on_both_sides() {
    let (mut i, mut j, mut to_i, mut to_j) = by_invite(local(0), local(1), Relation::Own, None);
    run(&mut i, &mut j, &mut to_i, &mut to_j);
    check_pair(&i, &j, Relation::Own);
}

#[test]
fn code_own_device() {
    let (mut i, mut j, mut to_i, mut to_j) =
        by_code(local(0), local(1), (Relation::Own, Relation::Own), None);
    run(&mut i, &mut j, &mut to_i, &mut to_j);
    check_pair(&i, &j, Relation::Own);
}

#[test]
fn link_person() {
    let (mut i, mut j, mut to_i, mut to_j) = by_invite(local(0), local(1), Relation::Person, None);
    run(&mut i, &mut j, &mut to_i, &mut to_j);
    check_pair(&i, &j, Relation::Person);
    assert!(matches!(
        j.outcome(),
        Some(Outcome::Paired { grant: None, .. })
    ));
}

#[test]
fn code_person() {
    let (mut i, mut j, mut to_i, mut to_j) = by_code(
        local(0),
        local(1),
        (Relation::Person, Relation::Person),
        None,
    );
    run(&mut i, &mut j, &mut to_i, &mut to_j);
    check_pair(&i, &j, Relation::Person);
}

#[test]
fn person_pairing_reaches_paired_with_its_grant() {
    let grant = Grant {
        folder: [5; 16],
        label: "Photos".into(),
        ..Grant::default()
    };
    let (mut i, mut j, mut to_i, mut to_j) =
        by_invite(local(0), local(1), Relation::Person, Some(grant.clone()));
    run(&mut i, &mut j, &mut to_i, &mut to_j);
    check_pair(&i, &j, Relation::Person);
    let Some(Outcome::Paired { grant: got, .. }) = j.outcome() else {
        panic!("{:?}", j.events)
    };
    assert_eq!(got.as_ref(), Some(&grant));
}

#[test]
fn relation_mismatch_is_refused() {
    let (mut i, mut j, mut to_i, mut to_j) =
        by_code(local(0), local(1), (Relation::Own, Relation::Person), None);
    run(&mut i, &mut j, &mut to_i, &mut to_j);
    assert_eq!(j.failed(), Some(Reason::RelationMismatch));
    assert_eq!(i.failed(), Some(Reason::RelationMismatch));
    assert!(i.outcome().is_none() && j.outcome().is_none());
}

#[test]
fn only_the_first_answer_of_the_user_counts() {
    let (mut i, mut j, mut to_i, mut to_j) = by_invite(local(0), local(1), Relation::Person, None);
    // Neither side has answered, so the first "yes" leaves the session waiting for the other one.
    (i.answer, j.answer) = (false, false);
    run(&mut i, &mut j, &mut to_i, &mut to_j);
    i.confirm(true, NOW, &mut to_j);
    // A second tap, or a "no" that comes after the "yes": nothing goes out and nothing ends.
    for again in [true, false] {
        let step = i.s.confirm(again, NOW);
        assert!(step.send.is_empty() && step.events.is_empty(), "{again}");
    }
    run(&mut i, &mut j, &mut to_i, &mut to_j);
    j.confirm(true, NOW, &mut to_i);
    run(&mut i, &mut j, &mut to_i, &mut to_j);
    assert!(i.outcome().is_some() && j.outcome().is_some());
    assert!(i.s.confirm(false, NOW).events.is_empty());
}
