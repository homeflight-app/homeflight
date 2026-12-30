//! A send whose receiver runs out of space: it goes on once there is some, unless it is cancelled or sent
//! again.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::fs;
use std::time::Duration;

use common::fake::{say, send_big};
use common::{Relay, delivered, fake_receiver, paired_cores, spools, state_of, until};
use hf_core::api::{Core, FileSource};
use hf_core::control::{self, Reply};
use hf_core::pipe::Receiver;
use hf_core::state::{self, State};
use hf_delivery::{FailReason, SendState};

fn no_space(state: &SendState) -> bool {
    matches!(state, SendState::Failed(FailReason::NoSpace, _))
}

/// The disk of `b` fills up at the second chunk, and has room later.
#[tokio::test(flavor = "multi_thread")]
async fn a_send_that_found_no_space_goes_on_when_asked() {
    let (a, _b, relay) = paired_cores().await;
    let (state, mut fake) = fake_receiver(&relay.homes.path().join("b")).await;
    a.start().await;
    let id = send_big(&relay, &a, 56 * 1024 * 1024).await;
    let transfer = second(&mut fake).await;
    let full = Reply::Decline {
        transfer,
        reason: 3,
    };
    say(&state, &fake, &full).await;
    until(&a, &id, no_space).await;
    assert_eq!(spools(&relay.homes.path().join("a")), 1);
    let more = Reply::Retry {
        transfer,
        chunks: vec![2],
        attempt: 3,
    };
    say(&state, &fake, &more).await;
    until(&a, &id, |s| !no_space(s)).await;
    let mut bytes = Vec::new();
    let going_on = async {
        loop {
            // What was offered as the push was stopped may be cut.
            let next = fake.next(&mut bytes).await;
            if next.is_ok_and(|(of, n)| of == transfer && n == 3) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let gone_on = tokio::time::timeout(Duration::from_secs(40), going_on).await;
    gone_on.expect("the last chunk within 40 s");
    a.stop().await;
}

/// Takes what is offered up to the second chunk, when the first is counted as taken: the transfer.
async fn second(fake: &mut Receiver) -> [u8; 16] {
    let second = async {
        let mut bytes = Vec::new();
        loop {
            match fake.next(&mut bytes).await {
                Ok((transfer, 2)) => return transfer,
                // The card of `a` too.
                Ok(_) => {}
                // A busy machine: the sender took back what it offered, and offers it again.
                Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
            }
        }
    };
    let second = tokio::time::timeout(Duration::from_mins(3), second).await;
    second.expect("the second chunk within 180 s")
}

/// A send from `a` whose second chunk of three found no space at `b`.
async fn full(relay: &Relay, a: &Core) -> (State, Receiver, String, [u8; 16]) {
    let (state, mut fake) = fake_receiver(&relay.homes.path().join("b")).await;
    a.start().await;
    let id = send_big(relay, a, 32 * 1024 * 1024 + 1).await;
    let transfer = second(&mut fake).await;
    let full = Reply::Decline {
        transfer,
        reason: 3,
    };
    say(&state, &fake, &full).await;
    until(a, &id, no_space).await;
    // The end is told while the try that heard it still holds the send.
    tokio::time::sleep(Duration::from_secs(1)).await;
    (state, fake, id, transfer)
}

#[tokio::test(flavor = "multi_thread")]
async fn sending_again_after_no_space_goes_on_with_the_same_transfer() {
    let (a, b, relay) = paired_cores().await;
    let (_, fake, id, _) = full(&relay, &a).await;
    fake.close().await;
    assert_eq!(a.retry(&id).await.unwrap(), id);
    assert!(!no_space(&state_of(&a, &id)));
    b.start().await;
    until(&a, &id, delivered).await;
    assert_eq!(a.transfers().len(), 1);
    let inbox = fs::read_dir(relay.homes.path().join("b/inbox")).unwrap();
    let files = inbox.filter(|f| f.as_ref().unwrap().path().is_file());
    assert_eq!(files.count(), 1);
    a.stop().await;
    b.stop().await;
}

/// It had the rest from somewhere else: sending it again by hand would leave it there twice.
#[tokio::test(flavor = "multi_thread")]
async fn a_send_that_found_no_space_takes_a_late_confirmation() {
    let (a, _b, relay) = paired_cores().await;
    let (state, fake, id, transfer) = full(&relay, &a).await;
    let ack = Reply::Ack {
        transfer,
        manifest_hash: [0; 32],
    };
    say(&state, &fake, &ack).await;
    until(&a, &id, |s| !no_space(s)).await;
    a.stop().await;
}

/// What `fake` hears until something new comes, or for `wait`: whether `transfer` is withdrawn, and the new one.
/// Nothing of `transfer` may come after it was withdrawn.
async fn heard(
    state: &State,
    fake: &mut Receiver,
    transfer: [u8; 16],
    wait: Duration,
) -> (bool, Option<String>) {
    let ring = state::prekey_ring(state).unwrap();
    let own = state::device_id_of(state).unwrap();
    let peer = hf_core::peer::find(state, "a", state::now()).unwrap();
    let issued = &state.devices.iter().find(|d| d.name == "a").unwrap().issued;
    let from_a = [(peer.prekey.identity, state::token(issued).unwrap())];
    let mut withdrawn = false;
    let listen = async {
        let mut bytes = Vec::new();
        loop {
            // What was offered as the push was stopped may be cut.
            let Ok((of, n)) = fake.next(&mut bytes).await else {
                tokio::time::sleep(Duration::from_millis(20)).await;
                continue;
            };
            if of == transfer {
                assert!(!withdrawn, "the object {n} after it was withdrawn");
            }
            let now = state::now();
            if let Some(said) = control::open_cancel(&bytes, &ring, &own, &from_a, now) {
                withdrawn |= said.1 == transfer;
            } else if of != transfer && control::open(state, &bytes, now).is_err() {
                return hex::encode(of);
            }
        }
    };
    let new = tokio::time::timeout(wait, listen).await.ok();
    (withdrawn, new)
}

/// What was sealed is of no use any more, and its half takes the room of the new one.
#[tokio::test(flavor = "multi_thread")]
async fn sending_a_changed_file_after_no_space_withdraws_the_old_one_first() {
    let (a, _b, relay) = paired_cores().await;
    let (state, mut fake, id, transfer) = full(&relay, &a).await;
    fs::write(relay.homes.path().join("big"), "something else").unwrap();
    let listen = heard(&state, &mut fake, transfer, Duration::from_mins(2));
    let (new, (withdrawn, first)) = tokio::join!(a.retry(&id), listen);
    assert!(withdrawn, "the new one came with the old one still there");
    assert_eq!(new.unwrap(), first.unwrap());
    assert_eq!(spools(&relay.homes.path().join("a")), 1);
    a.stop().await;
}

/// Not "send again": the same file sent once more would come twice when the old one goes on.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_send_of_the_same_file_takes_the_place_of_one_without_space() {
    let (a, _b, relay) = paired_cores().await;
    let (state, mut fake, id, transfer) = full(&relay, &a).await;
    let path = relay.homes.path().join("big");
    let other = relay.homes.path().join("other");
    fs::write(&other, "other").unwrap();
    // Another file leaves it as it is.
    let send = a.send_files("b", vec![FileSource::Path(other)]);
    let other = send.await.unwrap();
    assert!(no_space(&state_of(&a, &id)));
    a.cancel(&other).await.unwrap();
    // Nor does one that cannot be made.
    let gone = relay.homes.path().join("gone");
    let files = [path.clone(), gone].map(FileSource::Path);
    assert!(a.send_files("b", files.into()).await.is_err());
    assert!(no_space(&state_of(&a, &id)));

    let both = async {
        let listen = heard(&state, &mut fake, transfer, Duration::from_mins(2));
        let send = a.send_files("b", vec![FileSource::Path(path)]);
        let (new, (mut withdrawn, mut first)) = tokio::join!(send, listen);
        while first.as_ref() == Some(&other) {
            // What was left of it on its way.
            let more = heard(&state, &mut fake, transfer, Duration::from_mins(2)).await;
            (withdrawn, first) = (withdrawn | more.0, more.1);
        }
        (new, (withdrawn, first))
    };
    let (new, (withdrawn, first)) = both.await;
    assert!(withdrawn, "the new one came with the old one still there");
    assert_eq!(new.unwrap(), first.unwrap());
    let state = state_of(&a, &id);
    assert!(matches!(state, SendState::Cancelled(_)), "{state:?}");
    a.stop().await;
}

/// It says that it will go on, and does not once it is cancelled.
#[tokio::test(flavor = "multi_thread")]
async fn a_send_that_waits_for_space_can_be_cancelled() {
    let (a, _b, relay) = paired_cores().await;
    let (state, mut fake, id, transfer) = full(&relay, &a).await;
    let shown = a.transfers().remove(0);
    assert!(shown.can_cancel);
    assert_eq!(shown.phrase.key, "state.waiting_space");
    a.cancel(&id).await.unwrap();
    assert_eq!(spools(&relay.homes.path().join("a")), 0);
    let (withdrawn, _) = heard(&state, &mut fake, transfer, Duration::from_secs(40)).await;
    assert!(withdrawn);
    // Its receiver did not hear it, and has room.
    let more = Reply::Retry {
        transfer,
        chunks: vec![2],
        attempt: 3,
    };
    say(&state, &fake, &more).await;
    let (_, new) = heard(&state, &mut fake, transfer, Duration::from_secs(5)).await;
    assert_eq!(new, None);
    let shown = a.transfers().remove(0);
    assert!(matches!(shown.state, SendState::Cancelled(_)) && !shown.can_cancel);
    assert!(a.cancel(&id).await.is_err(), "it already ended");
    a.stop().await;
}
