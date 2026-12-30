//! `a` says that a guardian holds a send once the guardian said so, however late, and not before.

use std::time::Duration;

use hf_core::api::{Core, Event};
use hf_core::control::Reply;
use hf_delivery::SendState;

use super::common::trio::{Trio, trio};
use super::common::{Steps, WAITING, options, spools, state_of, until};
use super::fake::{Fake, b_is_offered, held_by_b, home, in_child, send, tid};

fn was_held(steps: &mut Steps) -> bool {
    let mut told = steps.waiting().into_iter();
    told.any(|e| matches!(e, Event::Transfer(t) if matches!(t.state, SendState::HeldBy(_))))
}

/// The guardian of a started `a`, and nothing of `b` but its mailbox.
async fn started() -> (Trio, Fake) {
    let t = trio().await;
    let b = Fake::new(&t, "b").await;
    t.a.start().await;
    b_is_offered(&t.a).await;
    (t, b)
}

async fn decline(b: &Fake, id: &str) {
    let transfer = tid(id);
    let reason = 3;
    b.control("a", &Reply::Decline { transfer, reason }).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_late_decline_is_heard() {
    if !in_child("confirmed::a_late_decline_is_heard") {
        return;
    }
    let (mut t, mut b) = started().await;
    let id = send(&t, "file", 9).await;
    b.hold().await;
    b.chunk(&id, 1).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(state_of(&t.a, &id), WAITING);
    decline(&b, &id).await;
    let offered = tokio::time::timeout(Duration::from_secs(20), b.hold()).await;
    assert!(offered.is_err(), "asked again");
    assert_eq!(state_of(&t.a, &id), WAITING);
    assert!(!was_held(&mut t.a_steps));
    t.a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_decline_after_the_confirmation_takes_it_back() {
    if !in_child("confirmed::a_decline_after_the_confirmation_takes_it_back") {
        return;
    }
    let (t, mut b) = started().await;
    let id = send(&t, "file", 9).await;
    let hold = b.hold().await;
    b.chunk(&id, 1).await;
    b.keep(&hold).await;
    held_by_b(&t.a, &id).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    decline(&b, &id).await;
    until(&t.a, &id, |s| *s == WAITING).await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(state_of(&t.a, &id), WAITING);
    t.a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn silence_is_not_a_yes_and_is_asked_three_times() {
    if !in_child("confirmed::silence_is_not_a_yes_and_is_asked_three_times") {
        return;
    }
    let (mut t, mut b) = started().await;
    let id = send(&t, "file", 9).await;
    for _ in 0..3 {
        b.hold().await;
        b.chunk(&id, 1).await;
    }
    let offered = tokio::time::timeout(Duration::from_secs(30), b.hold()).await;
    assert!(offered.is_err(), "asked a fourth time");
    assert_eq!(state_of(&t.a, &id), WAITING);
    assert!(!was_held(&mut t.a_steps));
    t.a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lost_confirmation_is_got_again_with_the_head_alone() {
    if !in_child("confirmed::a_lost_confirmation_is_got_again_with_the_head_alone") {
        return;
    }
    let (t, mut b) = started().await;
    let id = send(&t, "file", 9).await;
    b.hold().await;
    b.chunk(&id, 1).await;
    // What it says now is lost.
    let again = b.hold().await;
    assert_eq!(state_of(&t.a, &id), WAITING);
    b.keep(&again).await;
    held_by_b(&t.a, &id).await;
    let more = tokio::time::timeout(Duration::from_secs(10), b.chunk(&id, 1)).await;
    assert!(more.is_err(), "the chunk went again");
    t.a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_confirmation_after_a_restart_counts() {
    if !in_child("confirmed::a_confirmation_after_a_restart_counts") {
        return;
    }
    let (t, mut b) = started().await;
    let id = send(&t, "file", 9).await;
    let hold = b.hold().await;
    b.chunk(&id, 1).await;
    t.a.stop().await;
    let a_home = home(&t, "a");
    let Trio {
        a, homes, server, ..
    } = t;
    drop(a);
    let a = Core::open(options(&a_home).0).unwrap();
    assert_eq!(state_of(&a, &id), WAITING);
    a.start().await;
    b.keep(&hold).await;
    held_by_b(&a, &id).await;
    // Nor is it delivered, however often it is said.
    b.keep(&hold).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(state_of(&a, &id), SendState::HeldBy("b".into()));
    assert_eq!(spools(&a_home), 1);
    a.stop().await;
    drop((homes, server));
}
