//! A card or a folder list counts as received once its receiver `ack`s it; until then it is said again.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::path::Path;
use std::time::Duration;

use common::push::{Asleep, peer, state as state_of};
use common::{CHILD, Relay, device, fake_receiver, paired_cores, pipe_only, run_child};
use hf_core::api::Core;
use hf_core::control::{self, Reply};
use hf_core::pipe::Receiver;
use hf_core::replies::{Answer, Endpoint, Replier};
use hf_core::state::{self, State};
use hf_proto::common::Ext;
use hf_proto::control::Folders;
use hf_proto::identity::card::SignedCard;

/// Whether this is the process that runs the test `name`, with the queue's wait set to `secs`.
fn in_child(name: &str, secs: &str) -> bool {
    let child = std::env::var_os(CHILD).is_some();
    if !child {
        let envs = [
            (CHILD, "1"),
            ("HF_TEST_QUEUE_SECS", secs),
            ("HF_TEST_NO_LAN", "1"),
        ];
        run_child(name, &envs);
    }
    child
}

/// The next control `inbox` takes that `state` can read.
async fn heard(inbox: &mut Receiver, state: &State) -> Reply {
    let mut bytes = Vec::new();
    loop {
        inbox.next(&mut bytes).await.unwrap();
        if let Ok((_, reply)) = control::open(state, &bytes, state::now()) {
            return reply;
        }
    }
}

async fn eventually(secs: u64, what: &str, done: impl Fn() -> bool) {
    let reached = async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let reached = tokio::time::timeout(Duration::from_secs(secs), reached).await;
    assert!(reached.is_ok(), "{what}");
}

fn peer_name(core: &Core) -> String {
    core.destinations().remove(0).name
}

#[tokio::test(flavor = "multi_thread")]
async fn a_card_the_receiver_lost_is_sent_again() {
    if !in_child("a_card_the_receiver_lost_is_sent_again", "1") {
        return;
    }
    let (a, b, relay) = paired_cores().await;
    pipe_only(&a, &relay.server.url).await;
    pipe_only(&b, &relay.server.url).await;
    let (state, mut before) = fake_receiver(&relay.homes.path().join("b")).await;
    a.start().await;
    a.set_name("kitchen").await.unwrap();
    let lost = async {
        loop {
            if let Reply::Card(card) = heard(&mut before, &state).await
                && card.unverified().name == "kitchen"
            {
                break;
            }
        }
    };
    let lost = tokio::time::timeout(Duration::from_secs(20), lost).await;
    lost.expect("the card is taken");
    // Killed with it taken and not served; no newer card follows.
    before.close().await;
    b.start().await;
    eventually(30, "the card never came again", || {
        peer_name(&b) == "kitchen"
    })
    .await;
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn folders_the_receiver_lost_are_said_again() {
    if !in_child("folders_the_receiver_lost_are_said_again", "1") {
        return;
    }
    let (a, b, relay) = paired_cores().await;
    pipe_only(&a, &relay.server.url).await;
    pipe_only(&b, &relay.server.url).await;
    let home = relay.homes.path().join("b");
    let (state, mut before) = fake_receiver(&home).await;
    a.start().await;
    let photos = relay.homes.path().join("photos");
    std::fs::create_dir(&photos).unwrap();
    a.add_folder(photos, "photos").await.unwrap();
    let lost = async {
        loop {
            if let Reply::Folders(list) = heard(&mut before, &state).await
                && !list.folders.is_empty()
            {
                break;
            }
        }
    };
    let lost = tokio::time::timeout(Duration::from_secs(20), lost).await;
    lost.expect("the list is taken");
    before.close().await;
    b.start().await;
    let there = || !state_of(&home).devices[0].folders.is_empty();
    eventually(30, "the folders never came again", there).await;
    let a_home = relay.homes.path().join("a");
    eventually(30, "the list is not confirmed", || {
        folders_confirmed(&a_home)
    })
    .await;
    a.stop().await;
    b.stop().await;
}

fn card_of(state: &State) -> SignedCard {
    SignedCard::decode(&hex::decode(state.card.as_deref().unwrap()).unwrap()).unwrap()
}

/// Whether the device `home` paired with has `ack`ed its newest card.
fn confirmed(home: &Path) -> bool {
    peer(home).card_confirmed == card_of(&state_of(home)).unverified().seq
}

/// Whether the device `home` paired with has `ack`ed its newest folder list.
fn folders_confirmed(home: &Path) -> bool {
    peer(home).folders_confirmed == state_of(home).folders_issued
}

/// The queue's next look is 30 s away: what is confirmed sooner needed no repeat.
async fn a_new_card_is_acked_at_once(by_pipe: bool) {
    let (a, b, relay) = paired_cores().await;
    if by_pipe {
        pipe_only(&a, &relay.server.url).await;
        pipe_only(&b, &relay.server.url).await;
    }
    let home = relay.homes.path().join("a");
    b.start().await;
    eventually(15, "b is not connected", || b.diagnostics().relay_connected).await;
    // A state from before has nothing confirmed: the card goes once more.
    a.edit_state(|state| state.devices[0].card_confirmed = 0)
        .await
        .unwrap();
    a.start().await;
    eventually(15, "not said again to confirm", || confirmed(&home)).await;
    a.set_name("kitchen").await.unwrap();
    eventually(15, "no ack without a repeat", || confirmed(&home)).await;
    assert_eq!(peer_name(&b), "kitchen");
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_card_needs_no_repeat() {
    if !in_child("a_new_card_needs_no_repeat", "30") {
        return;
    }
    a_new_card_is_acked_at_once(false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_card_needs_no_repeat_by_the_pipe() {
    if !in_child("a_new_card_needs_no_repeat_by_the_pipe", "30") {
        return;
    }
    a_new_card_is_acked_at_once(true).await;
}

/// The cards and the registrations `inbox` takes in `secs`.
async fn taken(inbox: &mut Receiver, state: &State, secs: u64) -> (usize, usize) {
    let (mut cards, mut registrations) = (0, 0);
    let all = async {
        loop {
            match heard(inbox, state).await {
                Reply::Card(_) => cards += 1,
                Reply::PushRegistration(_) => registrations += 1,
                _ => {}
            }
        }
    };
    let _ = tokio::time::timeout(Duration::from_secs(secs), all).await;
    (cards, registrations)
}

#[tokio::test(flavor = "multi_thread")]
async fn one_who_never_acks_gets_it_three_times_more_at_each_start() {
    let name = "one_who_never_acks_gets_it_three_times_more_at_each_start";
    if !in_child(name, "1") {
        return;
    }
    let pair = Asleep::new(2).await;
    pair.pc.stop().await;
    pair.phone.set_name("renamed").await.unwrap();
    pair.phone
        .edit_state(|state| state.devices[0].registered = 0)
        .await
        .unwrap();
    let phone = pair.homes.path().join("phone");
    let (state, mut silent) = fake_receiver(&pair.pc_home()).await;
    pair.phone.start().await;
    // Each saying tries the direct way 5 s first, and the looks may wait 1, 2 and 4 s: the third repeat
    // may leave 27 s on. A fourth would show.
    let (cards, registrations) = taken(&mut silent, &state, 45).await;
    assert_eq!(cards, 4, "the card and three repeats");
    assert!(
        registrations > 0,
        "the registration does not wait for an ack"
    );
    assert_ne!(peer(&phone).registered, 0);
    assert!(!confirmed(&phone));
    pair.phone.stop().await;
    pair.phone.start().await;
    let (cards, _) = taken(&mut silent, &state, 45).await;
    assert_eq!(cards, 4, "counted again at the next start");
    pair.phone.stop().await;
    silent.close().await;
}

#[cfg(feature = "iroh")]
async fn endpoint(state: &State) -> Endpoint {
    std::sync::Arc::new(hf_core::net::bind(state).await.unwrap())
}

#[cfg(not(feature = "iroh"))]
#[allow(clippy::unused_async)]
async fn endpoint(_state: &State) -> Endpoint {
    Endpoint
}

/// The card of a third device: not one `a` may give.
async fn strangers_card(relay: &Relay) -> SignedCard {
    let home = relay.homes.path().join("c");
    device(&home, "c", &relay.server.url).await;
    card_of(&state_of(&home))
}

/// Sends `b` the control `reply` as `a`, and returns whether an `ack` comes back.
async fn acked(replier: &Replier, inbox: &mut Receiver, state: &State, reply: Reply) -> bool {
    let answer = Answer {
        to: hex::decode(&state.devices[0].identity)
            .unwrap()
            .try_into()
            .unwrap(),
        pipe: true,
        reply,
    };
    for task in replier.post(vec![answer]) {
        task.await.unwrap();
    }
    let ack = async { while !matches!(heard(inbox, state).await, Reply::Ack { .. }) {} };
    tokio::time::timeout(Duration::from_secs(10), ack)
        .await
        .is_ok()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repeated_card_is_acked_and_changes_nothing() {
    if !in_child("a_repeated_card_is_acked_and_changes_nothing", "30") {
        return;
    }
    let (_a, b, relay) = paired_cores().await;
    pipe_only(&b, &relay.server.url).await;
    let other = strangers_card(&relay).await;
    let (state, mut inbox) = fake_receiver(&relay.homes.path().join("a")).await;
    let home = relay.homes.path().join("b");
    let kept = || {
        let a = peer(&home);
        (a.card, a.name, a.card_told, a.card_confirmed)
    };
    let before = kept();
    b.start().await;
    let direct = endpoint(&state).await;
    let (messages, _said) = tokio::sync::mpsc::unbounded_channel();
    let replier = Replier::new(state.clone(), direct, Some(inbox.outbox()), messages);
    let card = |card| Reply::Card(Box::new(card));
    assert!(!acked(&replier, &mut inbox, &state, card(other)).await);
    for _ in 0..2 {
        let own = card(card_of(&state));
        assert!(acked(&replier, &mut inbox, &state, own).await);
        // A list no newer than the one held: none.
        let list = Folders {
            folders: Vec::new(),
            issued: 0,
            ext: Ext::default(),
        };
        assert!(acked(&replier, &mut inbox, &state, Reply::Folders(list)).await);
    }
    assert_eq!(kept(), before);
    b.stop().await;
    inbox.close().await;
}

/// The queue's next look is 30 s away: the second try does not wait for it.
#[tokio::test(flavor = "multi_thread")]
async fn a_card_that_was_lost_goes_again_within_seconds() {
    if !in_child("a_card_that_was_lost_goes_again_within_seconds", "30") {
        return;
    }
    let (a, b, relay) = paired_cores().await;
    pipe_only(&a, &relay.server.url).await;
    pipe_only(&b, &relay.server.url).await;
    let (state, mut inbox) = fake_receiver(&relay.homes.path().join("b")).await;
    a.start().await;
    a.set_name("kitchen").await.unwrap();
    let twice = async {
        let mut left = 2;
        while left > 0 {
            if let Reply::Card(card) = heard(&mut inbox, &state).await
                && card.unverified().name == "kitchen"
            {
                left -= 1;
            }
        }
    };
    let twice = tokio::time::timeout(Duration::from_secs(15), twice).await;
    twice.expect("the card goes twice within 15 s");
    a.stop().await;
}
