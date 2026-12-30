//! A paired device's newer card reaches the other (wire.md §3.3 rules 1 and 2, §7.2 type 7).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use common::people::people;
use common::{Relay, device, fake_receiver, paired_cores};
use hf_core::api::Core;
use hf_core::card::replace_card;
use hf_core::control::Reply;
use hf_core::replies::{Answer, Endpoint, Replier};
use hf_core::state::{self, FileStore, State, Store};
use hf_core::vault::FileVault;
use hf_proto::identity::card::SignedCard;

#[cfg(feature = "iroh")]
async fn endpoint(state: &State) -> Endpoint {
    Arc::new(hf_core::net::bind(state).await.unwrap())
}

/// A build without iroh answers by the pipe alone.
#[cfg(not(feature = "iroh"))]
#[allow(clippy::unused_async)]
async fn endpoint(_state: &State) -> Endpoint {
    Endpoint
}

fn state_of(home: &Path) -> State {
    let vault = Arc::new(FileVault::new(home.join("master.key")));
    FileStore::new(home.to_owned(), vault).load().unwrap()
}

/// What `core` calls the one device it is paired with.
fn peer_name(core: &Core) -> String {
    core.destinations().remove(0).name
}

async fn shows(core: &Core, name: &str) {
    let waited = async {
        while peer_name(core) != name {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let waited = tokio::time::timeout(Duration::from_mins(1), waited).await;
    assert!(waited.is_ok(), "stays {}", peer_name(core));
}

fn card_of(state: &State) -> SignedCard {
    SignedCard::decode(&hex::decode(state.card.as_deref().unwrap()).unwrap()).unwrap()
}

/// The next card of `state`, under `name`.
fn next_card(state: &mut State, name: &str) -> SignedCard {
    name.clone_into(&mut state.name);
    replace_card(state, state::now()).unwrap();
    card_of(state)
}

/// `b`, which is not running, sends `a` each of `cards`, in order.
async fn send_cards(relay: &Relay, cards: Vec<SignedCard>) {
    let a = state_of(&relay.homes.path().join("a"));
    let to = card_of(&a).unverified().identity;
    let (b, receiver) = fake_receiver(&relay.homes.path().join("b")).await;
    let direct = endpoint(&b).await;
    let (messages, _said) = tokio::sync::mpsc::unbounded_channel();
    let replier = Replier::new(b, direct, Some(receiver.outbox()), messages);
    for card in cards {
        let answer = Answer {
            to,
            pipe: true,
            reply: Reply::Card(Box::new(card)),
        };
        for task in replier.post(vec![answer]) {
            task.await.unwrap();
        }
    }
    receiver.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_renamed_device_shows_its_new_name_on_the_peer() {
    let (a, b, _relay) = paired_cores().await;
    a.start().await;
    b.start().await;
    a.set_name("kitchen").await.unwrap();
    shows(&b, "kitchen").await;
    a.set_name("study").await.unwrap();
    shows(&b, "study").await;
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_card_update_with_a_lower_seq_is_ignored() {
    let (a, _b, relay) = paired_cores().await;
    let mut b = state_of(&relay.homes.path().join("b"));
    let old = card_of(&b);
    let new = next_card(&mut b, "new");
    a.start().await;
    send_cards(&relay, vec![new]).await;
    shows(&a, "new").await;
    send_cards(&relay, vec![old]).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(peer_name(&a), "new");
    a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_card_update_from_another_identity_is_refused() {
    let (a, _b, relay) = paired_cores().await;
    let home = relay.homes.path().join("c");
    device(&home, "c", &relay.server.url).await;
    let mut c = state_of(&home);
    for _ in 0..5 {
        next_card(&mut c, "c");
    }
    let other = card_of(&c);
    let own = next_card(&mut state_of(&relay.homes.path().join("b")), "new");
    a.start().await;
    // Had the third device's card been kept, its higher seq would hide the one after it.
    send_cards(&relay, vec![other]).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(peer_name(&a), "b");
    send_cards(&relay, vec![own]).await;
    shows(&a, "new").await;
    a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_peer_that_was_off_gets_the_card_when_it_starts() {
    let (a, b, _relay) = paired_cores().await;
    a.start().await;
    a.set_name("kitchen").await.unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(peer_name(&b), "a");
    b.start().await;
    shows(&b, "kitchen").await;
    a.stop().await;
    b.stop().await;
}

/// Else they could call themselves what another person, or a device of the user's, is called here.
#[tokio::test(flavor = "multi_thread")]
async fn a_person_keeps_the_name_they_were_paired_with() {
    let t = people().await;
    t.a.start().await;
    t.b.start().await;
    for name in ["Mum", "My laptop"] {
        let held = t.peer("b").card;
        t.a.set_name(name).await.unwrap();
        let waited = async {
            while t.peer("b").card == held {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        };
        let waited = tokio::time::timeout(Duration::from_mins(1), waited).await;
        assert!(waited.is_ok(), "no new card");
        assert_eq!(peer_name(&t.b), "a");
    }
    t.a.stop().await;
    t.b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_name_of_an_own_device_is_cleaned() {
    let (a, b, _relay) = paired_cores().await;
    a.start().await;
    b.start().await;
    a.set_name("kit\u{200b}chen\n\u{202e}pc").await.unwrap();
    shows(&b, "kitchen pc").await;
    a.stop().await;
    b.stop().await;
}
