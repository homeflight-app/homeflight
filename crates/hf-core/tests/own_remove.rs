//! An own device that was removed learns it (wire §3.5 rule 3).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[allow(dead_code)]
#[path = "guardian_send/fake.rs"]
mod fake;

use std::fs;
use std::path::Path;
use std::time::Duration;

use common::people::store;
use common::trio::trio;
use common::{Relay, delivered, join_by_code, paired_cores, until};
use fake::{Fake, eventually};
use hf_core::api::{Core, FileSource, PairingStep};
use hf_core::control::{self, Reply};
use hf_core::state::{State, Store};
use hf_delivery::SendState;

fn state_of(relay: &Relay, name: &str) -> State {
    store(&relay.homes.path().join(name)).load().unwrap()
}

async fn send(homes: &Path, from: &Core, name: &str) -> String {
    let file = homes.join(name);
    fs::write(&file, name).unwrap();
    let to = from.destinations().remove(0).id;
    from.send_files(&to, vec![FileSource::Path(file)])
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_own_device_removed_while_off_is_told_and_its_sends_end() {
    let (a, b, relay) = paired_cores().await;
    let folder = relay.homes.path().join("photos");
    fs::create_dir(&folder).unwrap();
    a.start().await;
    a.add_folder(folder, "photos").await.unwrap();
    b.start().await;
    eventually(|| b.destinations()[0].folder.is_some()).await;
    a.stop().await;
    let id = send(relay.homes.path(), &b, "one").await;
    b.stop().await;
    // Removed with nothing running: only the state knows.
    let to = a.destinations().remove(0).id;
    a.remove_destination(&to).await.unwrap();
    assert!(a.destinations().is_empty());
    a.start().await;
    b.start().await;
    until(&b, &id, |s| matches!(s, SendState::Declined(_))).await;
    let left = b.destinations();
    assert_eq!(left.len(), 1);
    assert!(left[0].ended && left[0].folder.is_none());
    let forecast = b.forecast(&left[0].id, 1).await.unwrap();
    assert_eq!(forecast.phrases[0].key, "plan.blocked_revoked");
    // Nothing is left to say.
    eventually(|| state_of(&relay, "a").ending.is_empty()).await;
    b.remove_destination(&left[0].id).await.unwrap();
    assert!(b.destinations().is_empty());
    assert!(state_of(&relay, "b").ending.is_empty(), "nobody to tell");
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn pairing_again_makes_it_an_own_device_as_before() {
    let (a, b, mut relay) = paired_cores().await;
    a.start().await;
    b.start().await;
    let to = a.destinations().remove(0).id;
    a.remove_destination(&to).await.unwrap();
    eventually(|| b.destinations()[0].ended).await;
    let (a_id, b_id) = join_by_code(&a, &mut relay.a_events, &b).await;
    while !matches!(relay.a_events.next().await, PairingStep::Emojis { .. }) {}
    a.pair_confirm(&a_id, true);
    b.pair_confirm(&b_id, true);
    eventually(|| !b.destinations()[0].ended && !a.destinations().is_empty()).await;
    let id = send(relay.homes.path(), &b, "again").await;
    until(&b, &id, delivered).await;
    a.stop().await;
    b.stop().await;
}

/// `c`, also an own device of `b`, and `a` with the id of an earlier pairing, say that `a` and `b` parted.
#[tokio::test(flavor = "multi_thread")]
async fn nobody_else_can_say_it_nor_can_an_older_pairing() {
    let t = trio().await;
    let b = fake::store(&t, "b").load().unwrap();
    let relation = |hex: &str| hex::decode(hex).unwrap().try_into().unwrap();
    t.b.start().await;
    let of_a = relation(&fake::paired(&b, "a").relation);
    for (name, relation) in [("c", of_a), ("a", [7; 16])] {
        // The relay takes it only once `b` is there.
        let from = Fake::new(&t, name).await;
        from.control("b", &Reply::Revoked { relation }).await;
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(t.b.destinations().iter().all(|d| !d.ended));
    // With the right id `a` can, and only its own pair ends.
    let from = Fake::new(&t, "a").await;
    let relation = of_a;
    from.control("b", &Reply::Revoked { relation }).await;
    eventually(|| {
        let ended = t.b.destinations().into_iter().filter(|d| d.ended);
        ended.map(|d| d.name).eq(["a"])
    })
    .await;
    t.b.stop().await;
}

/// `b` is only at its relay mailbox: the direct path finds nobody.
#[tokio::test(flavor = "multi_thread")]
async fn with_no_direct_path_the_relay_brings_it() {
    let t = trio().await;
    let relation = fake::paired(&fake::store(&t, "b").load().unwrap(), "a")
        .relation
        .clone();
    let mut b = Fake::new(&t, "b").await;
    let mut all = t.a.destinations().into_iter();
    let id = all.find(|d| d.name == "b").unwrap().id;
    t.a.remove_destination(&id).await.unwrap();
    t.a.start().await;
    loop {
        let (_, _, bytes) = b.next().await;
        let now = hf_core::state::now();
        if let Ok((_, Reply::Revoked { relation: said })) = control::open(&b.state, &bytes, now) {
            assert_eq!(hex::encode(said), relation);
            break;
        }
    }
    t.a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_to_an_own_device_that_is_removed_is_cancelled_at_once() {
    let (a, b, relay) = paired_cores().await;
    a.start().await;
    // `b` is off.
    let id = send(relay.homes.path(), &a, "one").await;
    let to = a.destinations().remove(0).id;
    a.remove_destination(&to).await.unwrap();
    let state = common::state_of(&a, &id);
    assert!(matches!(state, SendState::Cancelled(_)), "{state:?}");
    a.stop().await;
    drop(b);
}
