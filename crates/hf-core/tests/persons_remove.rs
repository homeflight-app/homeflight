//! Ending a relation with a person (wire §3.5 rule 3).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::fs;
use std::time::Duration;

use common::people::{People, people, store};
use common::{CHILD, delivered, run_child, until};
use hf_core::api::{Core, Direction, FileSource};
use hf_core::state::Store;
use hf_delivery::SendState;

async fn running() -> People {
    let t = people().await;
    t.a.start().await;
    t.b.start().await;
    t
}

async fn stop(t: &People) {
    t.a.stop().await;
    t.b.stop().await;
}

async fn send(t: &People, from: &Core, name: &str) -> String {
    let file = t.homes.path().join(name);
    fs::write(&file, name).unwrap();
    let to = from.destinations().remove(0).id;
    let files = vec![FileSource::Path(file)];
    from.send_files(&to, files).await.unwrap()
}

/// The user of `core` takes the first send `id`, once it asks.
async fn accept(core: &Core, id: &str) {
    let asked = async {
        while core.accept_first(id, true).await.is_err() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let asked = tokio::time::timeout(Duration::from_secs(30), asked).await;
    assert!(asked.is_ok(), "never asked");
}

async fn eventually(what: &str, done: impl Fn() -> bool) {
    let reached = async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let reached = tokio::time::timeout(Duration::from_secs(30), reached).await;
    assert!(reached.is_ok(), "{what}");
}

fn sent(core: &Core, id: &str) -> SendState {
    let all = core.transfers().into_iter();
    let mut all = all.filter(|t| t.direction == Direction::Sent);
    all.find(|t| t.id == id).expect("listed").state
}

fn ended_by_peer(t: &People, home: &str) -> bool {
    t.peer(home).ended_by_peer
}

async fn remove(core: &Core) {
    let to = core.destinations().remove(0).id;
    core.remove_destination(&to).await.unwrap();
}

/// Makes `a` name a relation that `b` does not have, so that `b` ignores its `revoked`.
fn rename_relation(t: &People) {
    let home = store(&t.homes.path().join("a"));
    let mut state = home.load().unwrap();
    state.devices[0].relation = "00".repeat(16);
    home.save(&state).unwrap();
}

/// [`rename_relation`] with `a` stopped, so that no save of its own undoes it, then `a` connected again.
async fn restart_renamed(t: &People) {
    t.a.stop().await;
    rename_relation(t);
    t.a.start().await;
    // The removal unregisters the token only over a connection, and a delivery to `a` shows it has one.
    let back = send(t, &t.b, "back").await;
    until(&t.b, &back, delivered).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_a_person_stops_their_sends() {
    let t = running().await;
    let first = send(&t, &t.b, "one").await;
    until(&t.b, &first, delivered).await;
    restart_renamed(&t).await;
    remove(&t.a).await;
    let state = t.state("a");
    assert!(state.devices.is_empty() && state.ended.len() == 1);
    assert_eq!(state.ended[0], [0; 16], "the rename was lost");
    assert_eq!(state.ending.len(), 1);
    assert_eq!(state.ending[0].relation, state.ended[0]);
    // `b` has not heard of it: the relay refuses what it puts, and nothing is written.
    let next = send(&t, &t.b, "two").await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(!ended_by_peer(&t, "b"));
    assert!(!matches!(sent(&t.b, &next), SendState::Delivered(_)));
    let inbox = t.homes.path().join("a/inbox/b");
    assert!(inbox.join("one").exists() && !inbox.join("two").exists());
    stop(&t).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_under_way_is_declined_by_revoked() {
    let t = running().await;
    t.a.stop().await;
    let id = send(&t, &t.b, "one").await;
    remove(&t.a).await;
    t.a.start().await;
    eventually("still on its way", || {
        matches!(sent(&t.b, &id), SendState::Declined(_))
    })
    .await;
    assert!(ended_by_peer(&t, "b"));
    stop(&t).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_removed_side_sees_the_relation_ended() {
    let t = running().await;
    remove(&t.a).await;
    eventually("no notice", || ended_by_peer(&t, "b")).await;
    assert_eq!(t.b.destinations().len(), 1);
    eventually("still to be told", || {
        t.state("a").ending[0].token.is_empty()
    })
    .await;
    remove(&t.b).await;
    let state = t.state("b");
    assert!(state.devices.is_empty() && state.ending[0].token.is_empty());
    stop(&t).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn it_is_told_after_a_restart() {
    let t = people().await;
    t.b.start().await;
    // Removed with nothing running: only the state knows.
    remove(&t.a).await;
    assert!(!t.state("a").ending[0].token.is_empty());
    t.a.start().await;
    eventually("no notice", || ended_by_peer(&t, "b")).await;
    stop(&t).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn one_who_was_off_for_days_is_told_and_their_sends_end() {
    let t = people().await;
    t.b.start().await;
    let id = send(&t, &t.b, "one").await;
    t.b.stop().await;
    t.a.start().await;
    remove(&t.a).await;
    // Its tries of now end here: what tells `b` later is what was kept.
    t.a.stop().await;
    let home = store(&t.homes.path().join("a"));
    let mut state = home.load().unwrap();
    state.ending[0].at -= 13 * 24 * 3600;
    home.save(&state).unwrap();
    t.b.start().await;
    t.a.start().await;
    eventually("no notice", || ended_by_peer(&t, "b")).await;
    eventually("still on its way", || {
        matches!(sent(&t.b, &id), SendState::Declined(_))
    })
    .await;
    stop(&t).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn who_pairs_again_is_not_hurt_by_the_end_before() {
    let mut t = people().await;
    // Each removed the other while nothing ran: nobody can tell.
    remove(&t.a).await;
    remove(&t.b).await;
    t.pair_again().await;
    t.a.start().await;
    t.b.start().await;
    let id = send(&t, &t.b, "again").await;
    until(&t.b, &id, delivered).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(!ended_by_peer(&t, "b") && !ended_by_peer(&t, "a"));
    stop(&t).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_to_someone_who_removed_me_is_blocked_before_sealing() {
    let t = running().await;
    remove(&t.a).await;
    eventually("no notice", || ended_by_peer(&t, "b")).await;
    let to = t.b.destinations().remove(0).id;
    let forecast = t.b.forecast(&to, 1).await.unwrap();
    assert!(forecast.blocked);
    assert_eq!(forecast.phrases[0].key, "plan.blocked_revoked");
    let file = t.homes.path().join("late");
    fs::write(&file, "late").unwrap();
    assert!(
        t.b.send_files(&to, vec![FileSource::Path(file)])
            .await
            .is_err()
    );
    assert!(t.b.transfers().is_empty());
    stop(&t).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn pairing_again_after_removal_works() {
    let mut t = running().await;
    let old = t.peer("b").relation;
    remove(&t.a).await;
    eventually("no notice", || ended_by_peer(&t, "b")).await;
    // `b` did not remove `a`: the new relation takes the old one's place.
    t.pair_again().await;
    let new = t.peer("b");
    assert!(!new.ended_by_peer && new.relation != old);
    let id = send(&t, &t.b, "again").await;
    until(&t.b, &id, delivered).await;
    stop(&t).await;
}

/// Waits until both have the new pair in the place of the one with the relation `old`.
async fn same_new_pair(t: &People, old: &str) {
    eventually("still the old pair", || {
        let (a, b) = (t.peer("a").relation, t.peer("b").relation);
        a == b && a != old
    })
    .await;
}

/// `a` removed `b` and invites them again before `b` hears of it.
#[tokio::test(flavor = "multi_thread")]
async fn pairing_again_before_the_end_is_heard_works_on_both_sides() {
    let mut t = people().await;
    let old = t.peer("b");
    remove(&t.a).await;
    t.pair_again().await;
    t.a.start().await;
    t.b.start().await;
    same_new_pair(&t, &old.relation).await;
    assert_eq!(t.peer("b").inbox_dir, old.inbox_dir);
    // The word of the old end is told all the same: `b` may not have kept the new pair.
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(!ended_by_peer(&t, "b") && !ended_by_peer(&t, "a"));
    let id = send(&t, &t.b, "again").await;
    until(&t.b, &id, delivered).await;
    // `b` was invited: the first of `a` asks, as always.
    let id = send(&t, &t.a, "back").await;
    accept(&t.b, &id).await;
    until(&t.a, &id, delivered).await;
    stop(&t).await;
}

/// Inviting whom one already has: one new relation in the place of the one before.
#[tokio::test(flavor = "multi_thread")]
async fn inviting_someone_who_is_there_makes_the_pair_new() {
    let mut t = running().await;
    let id = send(&t, &t.a, "one").await;
    accept(&t.b, &id).await;
    until(&t.a, &id, delivered).await;
    let old = t.peer("a");
    t.pair_again().await;
    same_new_pair(&t, &old.relation).await;
    let new = t.peer("a");
    assert_eq!((new.grant, new.accepted), (old.grant, old.accepted));
    assert!(
        t.state("a")
            .ended
            .iter()
            .any(|r| hex::encode(r) == old.relation)
    );
    // Who was accepted is not asked about again.
    for from in [&t.a, &t.b] {
        let id = send(&t, from, "again").await;
        until(from, &id, delivered).await;
    }
    assert!(!ended_by_peer(&t, "b") && !ended_by_peer(&t, "a"));
    stop(&t).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn revoked_of_another_relation_is_ignored() {
    let t = running().await;
    restart_renamed(&t).await;
    remove(&t.a).await;
    assert_eq!(t.state("a").ended[0], [0; 16], "the rename was lost");
    eventually("still to be told", || {
        t.state("a").ending[0].token.is_empty()
    })
    .await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(!ended_by_peer(&t, "b"));
    stop(&t).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn who_ended_the_relation_gets_no_newer_card() {
    let t = running().await;
    eventually("no first card", || t.peer("a").card_confirmed > 0).await;
    let end = |ended: bool| {
        t.a.edit_state(move |state| state.devices[0].ended_by_peer = ended)
    };
    end(true).await.unwrap();
    t.a.set_name("kitchen").await.unwrap();
    // `b`, who here did not end it, would take the card.
    let first = t.peer("b").card;
    tokio::time::sleep(Duration::from_secs(8)).await;
    assert_eq!(t.peer("b").card, first);
    end(false).await.unwrap();
    t.a.start().await;
    eventually("no card", || t.peer("b").card != first).await;
    stop(&t).await;
}

/// The tries to tell of an end do not follow the looks of the queue, which others cause.
#[tokio::test(flavor = "multi_thread")]
async fn one_who_is_off_is_told_of_the_end_less_and_less_often() {
    const TRIES: &str = "HF_TEST_TRIES";
    if std::env::var_os(CHILD).is_none() {
        let dir = tempfile::TempDir::new().unwrap();
        let tries = dir.path().join("tries");
        let envs = [(CHILD, "1"), (TRIES, tries.to_str().unwrap())];
        let name = "one_who_is_off_is_told_of_the_end_less_and_less_often";
        return run_child(name, &envs);
    }
    let t = people().await;
    t.a.start().await;
    remove(&t.a).await;
    // The first try, and one more if the connections were being opened again.
    for _ in 0..20 {
        tokio::time::sleep(Duration::from_secs(1)).await;
        // A look at the queue.
        t.a.start().await;
    }
    let tries = fs::read_to_string(std::env::var_os(TRIES).unwrap()).unwrap();
    let tries = tries.lines().filter(|l| l.starts_with("revoked ")).count();
    assert!((1..=2).contains(&tries), "{tries} tries in 20 looks");
    assert!(!t.state("a").ending[0].token.is_empty());
    t.a.stop().await;
}
