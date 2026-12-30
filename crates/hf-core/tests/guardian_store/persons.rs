//! A guardian holds nothing from a person nor for one (wire §5.2 rule 1).

use hf_core::state::PairKind;

use super::common::people::take_for;
use super::common::trio::trio;
use super::{Sender, held};

/// `b` asks `a` to hold for `c` while `a` has `who` for a person.
async fn refused_with(who: &str) {
    let t = trio().await;
    take_for(&t.homes.path().join("a"), who, PairKind::Person);
    t.a.start().await;
    let mut b = Sender::new(&t).await;
    b.offer(&b.instructions([1; 16])).await;
    assert_eq!(b.declined().await, ([1; 16], 2));
    assert!(!held(&t, [1; 16]).exists());
    t.a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hold_from_a_person_is_declined() {
    refused_with("b").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hold_for_a_person_is_declined() {
    refused_with("c").await;
}
