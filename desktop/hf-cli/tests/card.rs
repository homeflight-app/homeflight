//! A home's card carries its relay's mailbox (§3.3 key 10): the fresh one `relay set` leaves, and the copy
//! a peer stores at pairing (§9.5).
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use common::{dirs, home, ok_json, start, start_relay};
use hf_crypto::ids::mailbox_id;
use hf_crypto::keys::{MailboxKey, Signer};
use hf_crypto::verify;
use hf_proto::common::PublicKey;
use hf_proto::identity::card::{RelayEntry, SignedCard};

fn state(home: &Path) -> serde_json::Value {
    common::state(home)
}

/// The mailbox of the home whose state this is: its id and its key.
fn mailbox(state: &serde_json::Value) -> (Vec<u8>, PublicKey) {
    let text = state["mailbox"].as_str().unwrap();
    let seed: [u8; 32] = hex::decode(text).unwrap().try_into().unwrap();
    let key = MailboxKey::from_seed(&seed).public();
    (mailbox_id(&key).to_vec(), key)
}

/// The one relay entry of `hex_card`, after the card's signature checks.
fn relay_of(hex_card: &str) -> RelayEntry {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let card = verify::card(
        SignedCard::decode(&hex::decode(hex_card).unwrap()).unwrap(),
        now,
    )
    .unwrap();
    assert_eq!(card.relays.len(), 1, "a card names one relay here");
    card.relays[0].clone()
}

/// Asserts that the card `hex_card`, as seen from the home at `home`, carries that home's mailbox.
fn carries_mailbox(home: &Path, hex_card: &str) {
    let (id, key) = mailbox(&state(home));
    assert_ne!(id, vec![0; 16], "the mailbox id is made from the key");
    assert_ne!(key.to_vec(), vec![0; 32], "the mailbox key is not zero");
    let entry = relay_of(hex_card);
    assert_eq!(entry.mailbox.to_vec(), id);
    assert_eq!(entry.mailbox_key, key);
}

#[tokio::test]
async fn a_fresh_home_card_carries_its_mailbox() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let card = state(&a)["card"].as_str().unwrap().to_owned();
    carries_mailbox(&a, &card);
}

#[tokio::test]
async fn a_peer_stores_the_card_with_its_mailbox() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;

    let (inviter, first) = start(&a, &["pair", "invite"]).await;
    let link = first["link"].as_str().unwrap().to_owned();
    ok_json(&b, &["pair", "join", &link]).await;
    let (ok, done) = inviter.finish().await;
    assert!(ok, "the inviter failed: {done}");

    let stored = state(&a)["devices"][0]["card"].as_str().unwrap().to_owned();
    carries_mailbox(&b, &stored);
    let stored = state(&b)["devices"][0]["card"].as_str().unwrap().to_owned();
    carries_mailbox(&a, &stored);
}
