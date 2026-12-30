//! A phone answering the relay's queries (wire §8.9): a wake token for who holds a relation's token,
//! sealed to that relation and to nobody else.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;
#[path = "common/sleeper.rs"]
mod sleeper;

use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Duration;

use common::push::{Asleep, open, peer, state};
use hf_core::api::{FileSource, Platform};
use hf_core::push::open_wake_answer;
use hf_core::state::{State, now};
use hf_crypto::ids::device_id;
use hf_crypto::keys::Signer;
use hf_crypto::{prekey_box, verify};
use hf_proto::common::{Id16, PublicKey};
use hf_proto::identity::card::SignedCard;
use hf_proto::identity::prekey::SignedPrekey;
use hf_transport_relay::{RelayConfig, RelaySender};
use sleeper::{Sleeper, quick};

/// What someone holding only the PC's send token to the phone asks the relay with.
struct Asker {
    relay: RelaySender,
    mailbox: Id16,
    token: [u8; 16],
    phone: Id16,
    identity: PublicKey,
    pc: State,
}

impl Asker {
    fn new(pc: &Path, phone: &Path) -> Asker {
        let held = peer(pc);
        let card = SignedCard::decode(&hex::decode(&held.card).unwrap()).unwrap();
        let entry = card.unverified().relays[0].clone();
        let identity = hf_core::state::identity_key(&state(phone)).unwrap();
        let identity = identity.public();
        let mut config = RelayConfig::new(entry.origin.clone(), entry.origin);
        config.dev = true;
        Asker {
            relay: RelaySender::new(config).unwrap(),
            mailbox: entry.mailbox,
            token: hex::decode(&held.token).unwrap().try_into().unwrap(),
            phone: device_id(&identity),
            identity,
            pc: state(pc),
        }
    }

    async fn wake(&self, about: &Id16) -> Option<Vec<u8>> {
        let asked = self
            .relay
            .wake_token_query(&self.mailbox, &self.token, about);
        asked.await.unwrap()
    }

    async fn card(&self, about: &Id16) -> Option<Vec<u8>> {
        let asked = self.relay.card_query(&self.mailbox, &self.token, about);
        asked.await.unwrap()
    }

    /// Until the phone's connection is up and registered.
    async fn phone_is_live(&self) {
        let up = async {
            while self
                .relay
                .presence(&self.mailbox, &self.token)
                .await
                .unwrap()
                .is_none()
            {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        };
        let up = tokio::time::timeout(Duration::from_secs(10), up).await;
        up.expect("the phone is live within 10 s");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_answer_is_sealed_to_the_contact_whoever_asks() {
    let paired = Asleep::new(1).await;
    let (pc, home) = (paired.pc_home(), paired.homes.path().join("phone"));
    let asker = Asker::new(&pc, &home);
    paired.phone.start().await;
    asker.phone_is_live().await;

    assert_eq!(
        asker.wake(&[9; 16]).await,
        None,
        "a query for another device"
    );
    assert_eq!(asker.card(&[9; 16]).await, None);
    assert!(asker.card(&asker.phone).await.is_some());
    let head = asker.wake(&asker.phone).await.expect("a wake token");
    let tokens = open_wake_answer(&asker.pc, &head, &asker.identity, now()).unwrap();
    assert_eq!(tokens.len(), 1);
    assert!(tokens[0].expires > now());
    assert!(open_wake_answer(&asker.pc, &head, &[1; 32], now()).is_none());
    assert!(open_wake_answer(&state(&home), &head, &asker.identity, now()).is_none());
    assert_eq!(
        asker.wake(&asker.phone).await,
        None,
        "again within 10 seconds"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_end_during_minting_sends_nothing() {
    let paired = Asleep::new(1).await;
    let home = paired.homes.path().join("phone");
    let asker = Asker::new(&paired.pc_home(), &home);
    drop(paired.phone_steps);
    drop(paired.phone);
    let paired_home = paired.homes;
    let url = state(&home).relay.unwrap().url;
    let (phone, _steps) = open(&home, Platform::Android, &url).await;
    phone.start().await;
    asker.phone_is_live().await;
    paired.keys.held.store(true, Ordering::SeqCst);

    let ends = async {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let end = phone.edit_state(|ended| ended.devices[0].ended_by_peer = true);
        end.await.unwrap();
        paired.keys.held.store(false, Ordering::SeqCst);
    };
    let (head, ()) = tokio::join!(asker.wake(&asker.phone), ends);
    assert_eq!(head, None);
    drop(paired_home);
}

#[test]
fn a_pc_answers_for_its_sleeping_phone() {
    quick("a_pc_answers_for_its_sleeping_phone", answers_for_it());
}

async fn answers_for_it() {
    let t = Sleeper::new().await;
    let asker = t.asker();
    asker.pc_is_live().await;
    assert_eq!(asker.wake(&[9; 16]).await, None);
    assert_eq!(asker.card(&[9; 16]).await, None);
    let boxed = asker.card(&asker.about).await.expect("the phone's prekey");
    let signed = prekey_box::open(&asker.token, &asker.about, &boxed).unwrap();
    let prekey = verify::prekey(signed, now()).unwrap();
    assert_eq!(prekey.identity, t.phone_identity());
    // A card query does not use up the wake query's turn.
    let head = asker.wake(&asker.about).await.expect("a wake token");
    let pc = t.pc_identity();
    let tokens = open_wake_answer(&t.person_state(), &head, &pc, now()).unwrap();
    assert!(tokens[0].expires > now());
    let phone = t.phone_identity();
    assert!(open_wake_answer(&t.person_state(), &head, &phone, now()).is_none());
    let pc_state = state(&t.asleep.pc_home());
    assert!(open_wake_answer(&pc_state, &head, &pc, now()).is_none());
}

#[test]
fn a_pc_answers_nothing_without_a_registration_or_for_an_ended_relation() {
    let name = "a_pc_answers_nothing_without_a_registration_or_for_an_ended_relation";
    quick(name, answers_nothing());
}

async fn answers_nothing() {
    let t = Sleeper::new().await;
    let asker = t.asker();
    asker.pc_is_live().await;
    let pc = &t.asleep.pc;
    let mut held = None;
    let forget = pc.edit_state(|pc| held = pc.devices[0].push_registration.take());
    forget.await.unwrap();
    assert!(held.is_some());
    assert_eq!(asker.wake(&asker.about).await, None, "no registration");
    // The PC does not restart: it reads the end when asked.
    let end = pc.edit_state(|pc| {
        pc.devices[0].push_registration = held;
        pc.shared[0].active = false;
    });
    end.await.unwrap();
    assert_eq!(asker.wake(&asker.about).await, None, "ended");
    assert_eq!(asker.card(&asker.about).await, None, "ended");
}

#[test]
fn a_pc_sends_nothing_for_a_relation_that_ends_while_it_mints() {
    let name = "a_pc_sends_nothing_for_a_relation_that_ends_while_it_mints";
    quick(name, ends_while_minting());
}

async fn ends_while_minting() {
    let t = Sleeper::new().await;
    let asker = t.asker();
    asker.pc_is_live().await;
    t.asleep.keys.held.store(true, Ordering::SeqCst);
    let ends = async {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let end = t.asleep.pc.edit_state(|pc| pc.shared[0].active = false);
        end.await.unwrap();
        t.asleep.keys.held.store(false, Ordering::SeqCst);
    };
    let (head, ()) = tokio::join!(asker.wake(&asker.about), ends);
    assert_eq!(head, None);
}

/// The person sends a file to the phone.
async fn send_to_phone(t: &Sleeper) {
    let file = t.asleep.homes.path().join("to-phone");
    std::fs::write(&file, "hello").unwrap();
    let to = hex::encode(t.phone_identity());
    let files = vec![FileSource::Path(file)];
    t.person.send_files(&to, files).await.unwrap();
}

#[test]
fn an_expired_wake_token_is_replaced_by_the_peers_pc() {
    let name = "an_expired_wake_token_is_replaced_by_the_peers_pc";
    quick(name, replaced_by_the_pc());
}

async fn replaced_by_the_pc() {
    let mut t = Sleeper::new().await;
    t.asker().pc_is_live().await;
    t.change_person(|state| state.devices[0].wake_tokens.clear())
        .await;
    // Only what rings from here on counts.
    while t.asleep.push.seen.try_recv().is_ok() {}
    send_to_phone(&t).await;
    // The person holds no token: the phone rings with the one the PC minted.
    t.asleep.push.wake().await;
    let held = t.person_state().devices;
    assert_eq!(held.len(), 1, "the PC is no device of the person");
    assert!(held[0].wake_tokens.iter().any(|w| w.expires > now()));
}

#[test]
fn a_stale_prekey_is_refreshed_from_the_peers_pc() {
    let name = "a_stale_prekey_is_refreshed_from_the_peers_pc";
    quick(name, refreshed_from_the_pc());
}

async fn refreshed_from_the_pc() {
    let t = Sleeper::new().await;
    t.asker().pc_is_live().await;
    // The person's copy of the phone's card is made 20 days old.
    let phone = state(&t.asleep.homes.path().join("phone"));
    let key = hf_core::state::identity_key(&phone).unwrap();
    let old = now() - 20 * 24 * 3600;
    t.change_person(|state| {
        let held = &mut state.devices[0];
        let card = SignedCard::decode(&hex::decode(&held.card).unwrap()).unwrap();
        let mut card = card.unverified().clone();
        let mut prekey = card.prekey.unverified().clone();
        prekey.created = old;
        card.prekey = key.sign(prekey);
        held.card = hex::encode(key.sign(card).encode());
        held.prekey.clear();
    })
    .await;
    send_to_phone(&t).await;
    let kept = t.person_state().devices.remove(0).prekey;
    let kept = SignedPrekey::decode(&hex::decode(kept).unwrap()).unwrap();
    assert!(kept.unverified().created > old);
}
