//! A send whose target is off is handed to a guardian. `a` sends, `b` guards, `c` is the target.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[path = "guardian_send/confirmed.rs"]
mod confirmed;
#[path = "guardian_send/fake.rs"]
mod fake;
#[path = "guardian_send/hand_over.rs"]
mod hand_over;
#[path = "guardian_send/persons.rs"]
mod persons;
#[path = "guardian_send/receipt.rs"]
mod receipt;
#[path = "guardian_send/removed.rs"]
mod removed;

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use common::trio::{Trio, trio};
use common::{WAITING, delivered, no_spools, options, run_child, spools, state_of, until};
use fake::{
    BIG, Fake, arrived, b_is_offered, eventually, held_by_b, hold, home, identity, in_child,
    objects, record, send, store, tid,
};
use hf_core::api::{Core, Event, NoteInput, Settings};
use hf_core::control::{self, Reply};
use hf_core::state::{self, Store};
use hf_delivery::SendState;

const WEEK: u64 = 7 * 24 * 3600;
/// Set in the second process of the expiry test: the home of the sender.
const LATER: &str = "HF_TEST_GUARDED_LATER";

#[tokio::test(flavor = "multi_thread")]
async fn a_send_to_an_off_pc_is_held_by_the_guardian() {
    if !in_child("a_send_to_an_off_pc_is_held_by_the_guardian") {
        return;
    }
    let t = trio().await;
    t.a.start().await;
    t.b.start().await;
    b_is_offered(&t.a).await;
    let file = send(&t, "file", BIG).await;
    let text = NoteInput::Text("hi".into());
    let note = t.a.send_note("c", text).await.unwrap();
    for id in [&file, &note] {
        held_by_b(&t.a, id).await;
    }
    eventually(|| objects(&hold(&t, &file)) == 2 && hold(&t, &note).exists()).await;
    // The guardian looks at what it holds, with `c` off and `a` there.
    tokio::time::sleep(Duration::from_secs(10)).await;
    t.a.stop().await;
    // From here on only the guardian has it to give.
    t.c.start().await;
    eventually(|| arrived(t.homes.path(), "file", BIG) && t.c.transfers().len() == 2).await;
    for id in [&file, &note] {
        eventually(|| !hold(&t, id).exists()).await;
    }
    // A guardian hands what it holds to nobody else.
    let given = fs::read_dir(home(&t, "a").join("held"));
    assert!(given.is_err() || given.is_ok_and(|mut dir| dir.next().is_none()));
    t.a.start().await;
    for id in [&file, &note] {
        until(&t.a, id, delivered).await;
    }
    // "Delivered" is told first and the spool goes just after.
    eventually(|| spools(&home(&t, "a")) == 0).await;
    assert_eq!(t.c.transfers().len(), 2, "received twice");
    for core in [&t.a, &t.b, &t.c] {
        core.stop().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn held_by_names_the_guardian() {
    let t = trio().await;
    t.a.start().await;
    t.b.start().await;
    let all = t.a.destinations();
    let b = all.iter().find(|d| d.name == "b").unwrap();
    t.a.rename_destination(&b.id, "Office").await.unwrap();
    b_is_offered(&t.a).await;
    let id = send(&t, "file", 9).await;
    until(&t.a, &id, |s| *s == SendState::HeldBy("Office".into())).await;
    let phrase = t.a.transfers().remove(0).phrase;
    assert_eq!(phrase.key, "state.held_by");
    assert!(phrase.params.iter().any(|(_, value)| value == "Office"));
    t.a.stop().await;
    t.b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_held_send_keeps_its_spool() {
    if !in_child("a_held_send_keeps_its_spool") {
        return;
    }
    let t = trio().await;
    t.a.start().await;
    t.b.start().await;
    b_is_offered(&t.a).await;
    let first = send(&t, "first", 9).await;
    held_by_b(&t.a, &first).await;
    // Looked at again and again, it stays as it is.
    tokio::time::sleep(Duration::from_secs(15)).await;
    held_by_b(&t.a, &first).await;
    let a_home = home(&t, "a");
    assert_eq!(spools(&a_home), 1);
    t.b.stop().await;
    t.a.stop().await;
    let Trio { a, c, homes, .. } = t;
    drop(a);
    let a = Core::open(options(&a_home).0).unwrap();
    assert_eq!(state_of(&a, &first), SendState::HeldBy("b".into()));
    // The guardian is gone: it arrives from here.
    c.start().await;
    a.start().await;
    until(&a, &first, delivered).await;
    assert!(arrived(homes.path(), "first", 9));
    no_spools(&a_home).await;
    a.stop().await;
    c.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_held_send_expires_with_its_envelope() {
    if let Some(home) = std::env::var_os(LATER) {
        let home = PathBuf::from(home);
        let a = Core::open(options(&home).0).unwrap();
        let id = a.transfers().remove(0).id;
        a.start().await;
        until(&a, &id, |s| matches!(s, SendState::Expired(_))).await;
        a.stop().await;
        assert_eq!(spools(&home), 0);
        return;
    }
    let t = trio().await;
    t.a.start().await;
    t.b.start().await;
    b_is_offered(&t.a).await;
    let id = send(&t, "file", 9).await;
    held_by_b(&t.a, &id).await;
    t.a.stop().await;
    t.b.stop().await;
    let a_home = home(&t, "a");
    assert_eq!(spools(&a_home), 1);
    drop(t.a);
    let later = (WEEK + 60).to_string();
    let envs = [
        (LATER, a_home.to_str().unwrap()),
        ("HF_CLI_TEST_NOW_OFFSET", later.as_str()),
    ];
    run_child("a_held_send_expires_with_its_envelope", &envs);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_guardian_that_declines_sends_it_back_to_the_queue() {
    if !in_child("a_guardian_that_declines_sends_it_back_to_the_queue") {
        return;
    }
    let mut t = trio().await;
    // Off, and `a` never gets the card that says so.
    let off = Settings {
        guardian: false,
        ..t.b.settings()
    };
    t.b.set_settings(off).await.unwrap();
    let b = store(&t, "b");
    let mut state = b.load().unwrap();
    let told = state.devices.iter_mut().find(|d| d.name == "a").unwrap();
    told.card_told = u64::MAX;
    // Nor by its greeting at the start: its next card is number 1 again, no news to `a`.
    state.card = None;
    b.save(&state).unwrap();
    t.a.start().await;
    t.b.start().await;
    b_is_offered(&t.a).await;
    let id = send(&t, "file", 9).await;
    tokio::time::sleep(Duration::from_secs(15)).await;
    assert_eq!(state_of(&t.a, &id), WAITING);
    let mut told = t.a_steps.waiting().into_iter();
    let held =
        |e: Event| matches!(e, Event::Transfer(t) if matches!(t.state, SendState::HeldBy(_)));
    assert!(!told.any(held));
    assert!(!hold(&t, &id).exists());
    t.c.start().await;
    until(&t.a, &id, delivered).await;
    for core in [&t.a, &t.b, &t.c] {
        core.stop().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_guardian_that_declined_is_not_asked_again() {
    if !in_child("a_guardian_that_declined_is_not_asked_again") {
        return;
    }
    let t = trio().await;
    let mut b = Fake::new(&t, "b").await;
    t.a.start().await;
    b_is_offered(&t.a).await;
    let id = send(&t, "first", 9).await;
    b.hold().await;
    b.chunk(&id, 1).await;
    let transfer = tid(&id);
    let reason = 3;
    b.control("a", &Reply::Decline { transfer, reason }).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(state_of(&t.a, &id), WAITING);
    let second = send(&t, "second", 9).await;
    // An offer takes the 10 s of the direct path and comes by the pipe.
    let offered = tokio::time::timeout(Duration::from_secs(30), b.hold()).await;
    assert!(offered.is_err(), "asked again");
    assert_eq!(state_of(&t.a, &second), WAITING);
    assert_eq!(spools(&home(&t, "a")), 2);
    t.a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_held_send_is_delivered_only_by_the_targets_ack() {
    if !in_child("a_held_send_is_delivered_only_by_the_targets_ack") {
        return;
    }
    let t = trio().await;
    let mut b = Fake::new(&t, "b").await;
    t.a.start().await;
    b_is_offered(&t.a).await;
    let id = send(&t, "file", 9).await;
    let hold = b.hold().await;
    b.chunk(&id, 1).await;
    let sent = record(&home(&t, "a").join("outgoing").join(&id));
    let manifest_hash = hex::decode(sent["manifest_hash"].as_str().unwrap()).unwrap();
    let ack = Reply::Ack {
        transfer: tid(&id),
        manifest_hash: manifest_hash.try_into().unwrap(),
    };
    // While it is handed over, and while it is pushed to `c` again.
    b.control("a", &ack).await;
    b.keep(&hold).await;
    held_by_b(&t.a, &id).await;
    for _ in 0..10 {
        tokio::time::sleep(Duration::from_secs(1)).await;
        b.control("a", &ack).await;
        b.keep(&hold).await;
        assert_eq!(state_of(&t.a, &id), SendState::HeldBy("b".into()));
    }
    assert_eq!(spools(&home(&t, "a")), 1);
    t.c.start().await;
    until(&t.a, &id, delivered).await;
    assert!(arrived(t.homes.path(), "file", 9));
    // And the guardian is told by `a` too.
    let a = identity(&store(&t, "a").load().unwrap());
    loop {
        let (_, _, bytes) = b.next().await;
        if control::open(&b.state, &bytes, state::now()).is_ok_and(|got| got == (a, ack.clone())) {
            break;
        }
    }
    t.a.stop().await;
    t.c.stop().await;
}
