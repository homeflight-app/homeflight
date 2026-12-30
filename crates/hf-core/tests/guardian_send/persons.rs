//! No send is left with a person's PC, and none to a person with an own one.

use std::time::Duration;

use hf_core::state::PairKind;

use super::common::people::take_for_running;
use super::common::trio::trio;
use super::common::{WAITING, state_of, until};
use super::fake::{b_is_offered, hold, in_child, send};

/// `a` has `who` for a person: with `c` off, its send stays with it although `b` is there.
async fn stays_here(who: &str) {
    let t = trio().await;
    t.a.start().await;
    t.b.start().await;
    // It would be handed over, were `who` an own device.
    b_is_offered(&t.a).await;
    take_for_running(&t.a, who, PairKind::Person).await;
    let phrase = t.a.forecast("c", 1).await.unwrap().phrases.remove(0);
    assert_ne!(phrase.key, "plan.held_by_guardian");
    let id = send(&t, "file", 9).await;
    until(&t.a, &id, |s| *s == WAITING).await;
    // Several looks of the queue.
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(state_of(&t.a, &id), WAITING);
    assert!(!hold(&t, &id).exists());
    t.a.stop().await;
    t.b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_is_not_left_with_a_person() {
    if in_child("persons::a_send_is_not_left_with_a_person") {
        stays_here("b").await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_to_a_person_is_not_left_with_an_own_guardian() {
    if in_child("persons::a_send_to_a_person_is_not_left_with_an_own_guardian") {
        stays_here("c").await;
    }
}
