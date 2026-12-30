//! The target is removed, here or on the guardian, while the other of the two is off or not told.

use std::time::Duration;

use super::common::trio::trio;
use super::common::{WAITING, until};
use super::fake::{
    arrived, b_is_offered, eventually, held_by_b, hold, in_child, in_child_with, send,
};
use super::receipt::restarted;

#[tokio::test(flavor = "multi_thread")]
async fn a_guardian_that_was_off_hears_that_the_target_is_gone() {
    let name = "removed::a_guardian_that_was_off_hears_that_the_target_is_gone";
    if !in_child_with(name, &[("HF_TEST_GREET_SECS", "1")]) {
        return;
    }
    let mut t = trio().await;
    t.a.start().await;
    t.b.start().await;
    b_is_offered(&t.a).await;
    let id = send(&t, "file", 9).await;
    held_by_b(&t.a, &id).await;
    t.b.stop().await;
    let mut all = t.a.destinations().into_iter();
    let c = all.find(|d| d.name == "c").unwrap().id;
    t.a.remove_destination(&c).await.unwrap();
    // The first tries are given up, and a restart does not make this device forget it.
    tokio::time::sleep(Duration::from_secs(40)).await;
    t.a.stop().await;
    t = restarted(t);
    assert!(hold(&t, &id).exists());
    t.a.start().await;
    t.b.start().await;
    eventually(|| !hold(&t, &id).exists()).await;
    t.c.start().await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(!arrived(t.homes.path(), "file", 9));
    for core in [&t.a, &t.b, &t.c] {
        core.stop().await;
    }
}

/// The guardian that removed the target does not hold it any more: the sender knows.
#[tokio::test(flavor = "multi_thread")]
async fn a_send_whose_target_the_guardian_removed_waits_here_again() {
    if !in_child("removed::a_send_whose_target_the_guardian_removed_waits_here_again") {
        return;
    }
    let t = trio().await;
    t.a.start().await;
    t.b.start().await;
    b_is_offered(&t.a).await;
    let id = send(&t, "file", 9).await;
    held_by_b(&t.a, &id).await;
    let mut all = t.b.destinations().into_iter();
    let c = all.find(|d| d.name == "c").unwrap().id;
    t.b.remove_destination(&c).await.unwrap();
    until(&t.a, &id, |s| *s == WAITING).await;
    assert!(!hold(&t, &id).exists());
    t.a.stop().await;
    t.b.stop().await;
}
