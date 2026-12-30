//! Pairing again with a person who is there: what is kept of the pair before until both have the new one.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::fs;
use std::time::Duration;

use common::people::{People, people, store, strangers};
use common::{delivered, state_of, until};
use hf_core::api::{Core, FileSource, NoteInput, PairStart, PairingStep};
use hf_core::state::{State, Store};
use hf_delivery::SendState;

async fn start(t: &People) {
    t.a.start().await;
    t.b.start().await;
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

/// A file each way arrives; `b`, who was invited, is asked about the first of `a`.
async fn both_ways(t: &People, name: &str) {
    let id = send(t, &t.b, &format!("{name} b")).await;
    until(&t.b, &id, delivered).await;
    let id = send(t, &t.a, &format!("{name} a")).await;
    let accept = async {
        while !t.peer("b").accepted && !t.peer("b").is_own() {
            let _ = t.b.accept_first(&id, true).await;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let accept = tokio::time::timeout(Duration::from_mins(1), accept).await;
    assert!(accept.is_ok(), "never asked");
    until(&t.a, &id, delivered).await;
}

async fn eventually(what: &str, done: impl Fn() -> bool) {
    let reached = async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let reached = tokio::time::timeout(Duration::from_mins(1), reached).await;
    assert!(reached.is_ok(), "{what}");
}

fn edit(t: &People, home: &str, change: impl FnOnce(&mut State)) {
    let store = store(&t.homes.path().join(home));
    let mut state = store.load().unwrap();
    change(&mut state);
    store.save(&state).unwrap();
}

/// Pairs again, cut before the home `without` keeps it.
async fn half_paired(t: &mut People, without: &str) {
    let before = t.state(without);
    t.pair_again().await;
    edit(t, without, |state| *state = before);
}

async fn cut_and_paired_later(without: &str) {
    let mut t = people().await;
    let old = t.peer("a").relation;
    half_paired(&mut t, without).await;
    start(&t).await;
    both_ways(&t, "cut").await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    for home in ["a", "b"] {
        assert!(!t.peer(home).ended_by_peer);
    }
    // The next try does it, and the one before is over on both sides.
    t.pair_again().await;
    eventually("still the old pair", || {
        let (a, b) = (t.peer("a").relation, t.peer("b").relation);
        a == b && a != old
    })
    .await;
    both_ways(&t, "new").await;
    stop(&t).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_pair_the_invited_did_not_keep_leaves_the_one_before() {
    cut_and_paired_later("b").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_pair_the_inviter_did_not_keep_leaves_the_one_before() {
    cut_and_paired_later("a").await;
}

/// The same with one of my own devices.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_own_pair_one_side_did_not_keep_leaves_the_one_before() {
    let mut t = strangers().await;
    pair_own(&mut t).await;
    let (old, before) = (t.peer("a").relation, t.state("a"));
    pair_own(&mut t).await;
    edit(&t, "a", |state| *state = before);
    start(&t).await;
    both_ways(&t, "cut").await;
    pair_own(&mut t).await;
    eventually("still the old pair", || {
        let (a, b) = (t.peer("a").relation, t.peer("b").relation);
        a == b && a != old
    })
    .await;
    both_ways(&t, "new").await;
    stop(&t).await;
}

async fn pair_own(t: &mut People) {
    t.a_steps.waiting();
    t.b_steps.waiting();
    let (id, code) = t.shown(PairStart::InviteOwnCode).await;
    let ends = t.end(id, PairStart::JoinCode(code), false).await;
    let paired = |step: &PairingStep| matches!(step, PairingStep::Paired { .. });
    assert!(paired(&ends.0) && paired(&ends.1), "{ends:?}");
}

/// `a` removed `b`, and only `a` kept the new pair: `b` is told that the one it has is over.
#[tokio::test(flavor = "multi_thread")]
async fn one_removed_who_did_not_keep_the_new_pair_hears_of_the_end() {
    let mut t = people().await;
    let to = t.a.destinations().remove(0).id;
    t.a.remove_destination(&to).await.unwrap();
    half_paired(&mut t, "b").await;
    stop(&t).await;
    start(&t).await;
    eventually("no notice", || t.peer("b").ended_by_peer).await;
    stop(&t).await;
}

/// The new pair still waits for `b`, who never kept it: the end is said of the one `b` has.
#[tokio::test(flavor = "multi_thread")]
async fn removing_someone_whose_new_pair_waits_ends_the_one_they_have() {
    let mut t = people().await;
    half_paired(&mut t, "b").await;
    start(&t).await;
    both_ways(&t, "cut").await;
    let to = t.a.destinations().remove(0).id;
    t.a.remove_destination(&to).await.unwrap();
    assert_eq!(t.state("a").ended.len(), 2);
    eventually("no notice", || t.peer("b").ended_by_peer).await;
    stop(&t).await;
}

/// Who removed the other takes nothing by the old pair, though the other kept it with the new one.
#[tokio::test(flavor = "multi_thread")]
async fn one_removed_gets_nothing_back_by_the_pair_before() {
    let mut t = people().await;
    let to = t.a.destinations().remove(0).id;
    t.a.remove_destination(&to).await.unwrap();
    half_paired(&mut t, "a").await;
    start(&t).await;
    let file = t.homes.path().join("late");
    fs::write(&file, "late").unwrap();
    let to = t.b.destinations().remove(0).id;
    let _ = t.b.send_files(&to, vec![FileSource::Path(file)]).await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(t.state("a").devices.is_empty() && t.a.transfers().is_empty());
    eventually("no notice", || t.peer("b").ended_by_peer).await;
    stop(&t).await;
}

/// What `b` sent while `a` was away waits for the pair that is there when `a` comes back.
async fn what_waits_goes_once(forgotten: bool) {
    let mut t = people().await;
    t.b.start().await;
    let id = send(&t, &t.b, "one").await;
    // Three chunks.
    let big = t.homes.path().join("big");
    fs::write(&big, vec![7; 40 << 20]).unwrap();
    let to = t.b.destinations().remove(0).id;
    let files = vec![FileSource::Path(big)];
    let big = t.b.send_files(&to, files).await.unwrap();
    until(&t.b, &id, |state| matches!(state, SendState::Waiting(_))).await;
    t.b.stop().await;
    if forgotten {
        edit(&t, "a", |state| state.devices.clear());
    }
    t.pair_again().await;
    start(&t).await;
    until(&t.b, &id, delivered).await;
    until(&t.b, &big, delivered).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let inbox = t.homes.path().join("a/inbox").join(t.peer("a").inbox_dir);
    let names = fs::read_dir(inbox).unwrap();
    let mut names: Vec<_> = names.map(|e| e.unwrap().file_name()).collect();
    names.sort();
    assert_eq!(names, ["big", "one"]);
    assert_eq!(t.a.transfers().len(), 2);
    stop(&t).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn what_waited_for_the_pair_before_arrives_once() {
    what_waits_goes_once(false).await;
}

/// `a` never kept the pair before: nothing of it is taken there.
#[tokio::test(flavor = "multi_thread")]
async fn what_waited_for_a_pair_the_other_never_had_arrives_once() {
    what_waits_goes_once(true).await;
}

/// The same with a text, and both on all the time: it does not wait for the next look.
#[tokio::test(flavor = "multi_thread")]
async fn a_text_for_a_pair_the_other_never_had_arrives_soon_after_the_next() {
    let mut t = people().await;
    start(&t).await;
    let forget = |state: &mut State| state.devices.clear();
    t.b.edit_state(forget).await.unwrap();
    let to = t.a.destinations().remove(0).id;
    let id = t.a.send_note(&to, NoteInput::Text("hello".into()));
    let id = id.await.unwrap();
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert!(!delivered(&state_of(&t.a, &id)));
    t.pair_again().await;
    let paired = std::time::Instant::now();
    let accept = async {
        while t.b.accept_first(&id, true).await.is_err() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let accept = tokio::time::timeout(Duration::from_secs(45), accept).await;
    assert!(accept.is_ok(), "stays {:?}", state_of(&t.a, &id));
    until(&t.a, &id, delivered).await;
    assert!(paired.elapsed() < Duration::from_secs(20), "{paired:?}");
    stop(&t).await;
}

/// Who removes the other takes back what waits for them, also once they pair again.
#[tokio::test(flavor = "multi_thread")]
async fn what_waited_for_one_i_removed_never_goes() {
    let mut t = people().await;
    t.b.start().await;
    let id = send(&t, &t.b, "one").await;
    let to = t.b.destinations().remove(0).id;
    t.b.remove_destination(&to).await.unwrap();
    let cancelled = || matches!(state_of(&t.b, &id), SendState::Cancelled(_));
    assert!(cancelled());
    t.pair_again().await;
    start(&t).await;
    let id_new = send(&t, &t.b, "two").await;
    until(&t.b, &id_new, delivered).await;
    assert!(matches!(state_of(&t.b, &id), SendState::Cancelled(_)));
    assert_eq!(t.a.transfers().len(), 1);
    stop(&t).await;
}

/// Its pair is one whose other side never answered.
fn halve(state: &mut State) {
    state.half = std::mem::take(&mut state.devices);
    state.half[0].inbox_dir.clear();
}

/// Only `b` kept the pair, for its yes never reached `a`: once both are there `a` has it too.
async fn half_paired_first(own: bool) {
    let mut t = strangers().await;
    if own {
        pair_own(&mut t).await;
    } else {
        t.pair_again().await;
    }
    edit(&t, "a", halve);
    assert!(t.a.destinations().is_empty());
    start(&t).await;
    eventually("never paired", || !t.a.destinations().is_empty()).await;
    assert!(t.state("a").half.is_empty());
    both_ways(&t, "half").await;
    stop(&t).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_first_pair_only_the_other_side_kept_is_made_whole() {
    half_paired_first(false).await;
    half_paired_first(true).await;
}

/// `a` says yes and `b` leaves, or says no: `a` keeps it apart only when `b` may have it, and shows nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_yes_that_nobody_answers_makes_no_pair() {
    for leaves in [true, false] {
        let mut t = strangers().await;
        let (id, code) = t.shown(PairStart::InviteOwnCode).await;
        let other = t.b.pair_start(PairStart::JoinCode(code)).await.unwrap();
        for steps in [&mut t.a_steps, &mut t.b_steps] {
            assert!(matches!(steps.next().await, PairingStep::Emojis { .. }));
        }
        t.a.pair_confirm(&id, true);
        tokio::time::sleep(Duration::from_millis(500)).await;
        if leaves {
            t.b.pair_cancel(&other);
        } else {
            t.b.pair_confirm(&other, false);
        }
        assert!(matches!(t.a_steps.next().await, PairingStep::Failed(_)));
        assert_eq!(t.state("a").half.len(), usize::from(leaves));
        start(&t).await;
        tokio::time::sleep(Duration::from_secs(4)).await;
        assert!(t.a.destinations().is_empty() && t.b.destinations().is_empty());
        stop(&t).await;
    }
}

/// `b` sends before `a` knows that it has the pair, there or away: it waits, is never refused and arrives once.
#[tokio::test(flavor = "multi_thread")]
async fn what_the_other_side_of_a_half_pair_sends_arrives_once() {
    for there in [true, false] {
        let mut t = strangers().await;
        t.pair_again().await;
        t.b.start().await;
        edit(&t, "a", halve);
        if there {
            t.a.start().await;
        }
        let id = send(&t, &t.b, "early").await;
        if !there {
            until(&t.b, &id, |state| matches!(state, SendState::Waiting(_))).await;
            t.a.start().await;
        }
        let began = std::time::Instant::now();
        loop {
            let state = state_of(&t.b, &id);
            if delivered(&state) {
                break;
            }
            let bad = matches!(state, SendState::Declined(_) | SendState::Failed(..));
            assert!(!bad && began.elapsed().as_secs() < 100, "{state:?}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
        let inbox = t.homes.path().join("a/inbox").join(t.peer("a").inbox_dir);
        assert_eq!(fs::read_dir(inbox).unwrap().count(), 1);
        assert_eq!(t.a.transfers().len(), 1);
        stop(&t).await;
    }
}

/// `b` kept the pair and removed `a`, which never knew of it: nothing of it is left, nor of one a week old.
#[tokio::test(flavor = "multi_thread")]
async fn a_half_pair_goes_when_the_other_side_ends_it_or_a_week_passes() {
    let mut t = strangers().await;
    t.pair_again().await;
    edit(&t, "a", halve);
    let to = t.b.destinations().remove(0).id;
    t.b.remove_destination(&to).await.unwrap();
    start(&t).await;
    eventually("still kept", || t.state("a").half.is_empty()).await;
    assert!(t.state("a").devices.is_empty());
    stop(&t).await;

    let mut t = strangers().await;
    t.pair_again().await;
    edit(&t, "a", |state| {
        halve(state);
        state.half[0].paired -= 8 * 24 * 3600;
    });
    t.a.start().await;
    eventually("still on the disk", || t.state("a").half.is_empty()).await;
    t.a.stop().await;
}

/// It wins over the one before, and one given later over both. Who typed none keeps theirs.
#[tokio::test(flavor = "multi_thread")]
async fn the_name_typed_for_a_new_pair_is_the_one_that_stays() {
    let to = |core: &Core| core.destinations().remove(0).id;
    for name in ["Eva", "Lola"] {
        let mut t = people().await;
        t.a.rename_destination(&to(&t.a), "Ana").await.unwrap();
        t.b.rename_destination(&to(&t.b), "Mar").await.unwrap();
        t.pair_again_as("Eva").await;
        if name != "Eva" {
            t.a.rename_destination(&to(&t.a), name).await.unwrap();
        }
        start(&t).await;
        both_ways(&t, "first").await;
        let named = || t.peer("a").label == name && t.peer("a").inbox_dir == name;
        eventually("another name", named).await;
        assert_eq!(t.b.destinations()[0].name, "Mar");
        both_ways(&t, "second").await;
        let inbox = t.homes.path().join("a/inbox").join(name);
        assert!(inbox.join("second b").is_file());
        stop(&t).await;
    }
}
