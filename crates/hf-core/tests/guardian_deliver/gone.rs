//! What is held for or from a device that this one removed is not delivered.

use std::fs;
use std::time::Duration;

use super::common::trio::{Trio, trio};
use super::{DAY, FILE, Raw, Sealed, held, home, in_child, sealed, stored, until};

/// `a` holds a send from `b` for `c`.
async fn holding() -> (Trio, Sealed, Raw) {
    let t = trio().await;
    let sealed = sealed(&t).await;
    t.a.start().await;
    let b = Raw::new(&t, "b").await;
    b.hand_over(&sealed, DAY).await;
    stored(&t, &sealed).await;
    (t, sealed, b)
}

async fn nothing_arrives(t: &Trio) {
    t.c.start().await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(fs::read(home(t, "c").join("inbox").join(FILE)).is_err());
    t.a.stop().await;
    t.c.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_the_target_or_the_signer_deletes_the_hold() {
    if !in_child("gone::removing_the_target_or_the_signer_deletes_the_hold") {
        return;
    }
    for name in ["c", "b"] {
        let (t, sealed, _b) = holding().await;
        let mut all = t.a.destinations().into_iter();
        let gone = all.find(|d| d.name == name).unwrap().id;
        t.a.remove_destination(&gone).await.unwrap();
        assert!(!held(&t, sealed.tid).exists(), "`{name}` is gone");
        nothing_arrives(&t).await;
    }
}

/// A removal that was cut, or that could not delete it then. The guardian is stopped meanwhile: a try
/// under way, which `remove_destination` ends by deleting the hold, would still deliver it here.
#[tokio::test(flavor = "multi_thread")]
async fn a_hold_for_a_device_that_is_gone_is_not_delivered() {
    if !in_child("gone::a_hold_for_a_device_that_is_gone_is_not_delivered") {
        return;
    }
    let (t, sealed, _b) = holding().await;
    t.a.stop().await;
    let edit =
        t.a.edit_state(|state| state.devices.retain(|d| d.name != "c"));
    edit.await.unwrap();
    assert!(held(&t, sealed.tid).exists());
    t.a.start().await;
    nothing_arrives(&t).await;
    until(|| !held(&t, sealed.tid).exists()).await;
}
