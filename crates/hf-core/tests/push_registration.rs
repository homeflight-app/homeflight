//! My PCs can wake my phone (wire §7.2 type 14, §11.2 rule 6).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::{Duration, UNIX_EPOCH};

use common::push::{Asleep, peer, state};
use common::{delivered, spools, state_of, until};
use hf_core::api::{Core, PushService};
use hf_core::state::Device;
use hf_delivery::{SendState, WaitReason};
use hf_proto::identity::card::SignedCard;

const OPENS: SendState = SendState::Waiting(WaitReason::OpensApp);
const DAY: u64 = 24 * 3600;

fn now() -> u64 {
    UNIX_EPOCH.elapsed().unwrap().as_secs()
}

/// Changes what `home` keeps of the device it paired with first.
async fn change(core: &Core, change: impl FnOnce(&mut Device) + Send) {
    let edit = core.edit_state(|state| change(&mut state.devices[0]));
    edit.await.unwrap();
}

/// The PC holds no wake token that lasts: as a day after the last exchange.
fn expire_tokens(device: &mut Device) {
    for token in &mut device.wake_tokens {
        token.expires = now() - 1;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_phone_registers_with_its_own_pcs() {
    let pair = Asleep::new(2).await;
    let held = peer(&pair.pc_home()).push_registration.unwrap();
    assert_eq!(held.valid_until, held.issued + 7 * DAY);
    let phone = peer(&pair.homes.path().join("phone"));
    assert_eq!(phone.registered, held.issued);
    assert!(phone.push_registration.is_none(), "a PC sends none");
    assert!(!format!("{held:?}").contains("fcm-token"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pc_wakes_the_phone_two_days_after_the_last_exchange() {
    let mut pair = Asleep::new(30).await;
    change(&pair.pc, |d| {
        expire_tokens(d);
        let held = d.push_registration.as_mut().unwrap();
        held.issued -= 2 * DAY;
        held.valid_until -= 2 * DAY;
    })
    .await;
    let id = pair.send("file.txt").await;
    let token = pair.push.wake().await.token;
    assert!(token.expires > now() && token.expires <= now() + DAY);
    let kept = hex::encode(token.encode());
    let tokens = peer(&pair.pc_home()).wake_tokens;
    assert!(tokens.iter().any(|t| t.bytes == kept), "not minted again");
    pair.phone.start().await;
    until(&pair.pc, &id, delivered).await;
}

/// The send waits for the app and nothing rings.
async fn waits(pair: &mut Asleep) {
    let id = pair.send("file.txt").await;
    until(&pair.pc, &id, |s| *s == OPENS).await;
    assert!(pair.push.seen.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_registration_older_than_seven_days_is_not_used() {
    let mut pair = Asleep::new(2).await;
    change(&pair.pc, |d| {
        d.wake_tokens.clear();
        let held = d.push_registration.as_mut().unwrap();
        held.issued -= 7 * DAY + 1;
        held.valid_until -= 7 * DAY + 1;
    })
    .await;
    waits(&mut pair).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_registration_with_another_mailbox_is_kept_and_not_used() {
    let mut pair = Asleep::new(2).await;
    change(&pair.pc, |d| {
        d.wake_tokens.clear();
        d.push_registration.as_mut().unwrap().mailbox = "07".repeat(16);
    })
    .await;
    waits(&mut pair).await;
    assert!(peer(&pair.pc_home()).push_registration.is_some());
}

/// The push token in what the PC keeps of the phone.
fn push_token(home: &Path) -> String {
    let held = serde_json::to_value(peer(home).push_registration).unwrap();
    held["push"]["token"].as_str().unwrap().to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_push_token_reaches_the_pc_and_the_old_tokens_go() {
    let pair = Asleep::new(2).await;
    let home = pair.pc_home();
    assert_eq!(push_token(&home), "fcm-token");
    // Those of the pairing are seconds old: they are made an hour old, or they would count as handed
    // over with the new push token.
    change(&pair.pc, |d| {
        d.wake_tokens.iter_mut().for_each(|t| t.expires -= 3600);
    })
    .await;
    let old = peer(&home).wake_tokens;
    assert!(!old.is_empty());
    pair.phone.start().await;
    pair.phone
        .set_push_token(PushService::Fcm, "new-token", "project", false)
        .await
        .unwrap();
    let told = async {
        while push_token(&home) != "new-token" {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let told = tokio::time::timeout(Duration::from_secs(45), told).await;
    told.expect("the new registration within 45 s");
    let held = peer(&home).wake_tokens;
    assert!(
        old.iter().all(|t| !held.contains(t)),
        "an old token is left"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_push_token_taken_back_is_not_used_once_the_new_card_is_there() {
    let mut pair = Asleep::new(2).await;
    let home = pair.pc_home();
    pair.phone.start().await;
    pair.phone.clear_push_token().await.unwrap();
    // Nothing left to forget.
    pair.phone.clear_push_token().await.unwrap();
    let told = async {
        while card_wake(&home) != 0 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let told = tokio::time::timeout(Duration::from_secs(45), told).await;
    told.expect("the new card within 45 s");
    let held = peer(&home);
    assert!(held.wake_tokens.is_empty() && held.push_registration.is_none());
    pair.phone.stop().await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let id = pair.send("file.txt").await;
    let rang = tokio::time::timeout(Duration::from_secs(6), pair.push.seen.recv()).await;
    assert!(rang.is_err(), "it rang");
    pair.phone.start().await;
    until(&pair.pc, &id, delivered).await;
}

/// How the card that `home` holds of the phone says to wake it.
fn card_wake(home: &Path) -> u64 {
    let card = hex::decode(peer(home).card).unwrap();
    SignedCard::decode(&card).unwrap().unverified().wake
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mint_the_relay_does_not_answer_loses_nothing() {
    let mut pair = Asleep::new(30).await;
    let home = pair.pc_home();
    change(&pair.pc, |d| d.wake_tokens.clear()).await;
    pair.keys.shut.store(true, Ordering::SeqCst);
    let id = pair.send("file.txt").await;
    let asked = async {
        while pair.keys.refused.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let asked = tokio::time::timeout(Duration::from_secs(20), asked).await;
    asked.expect("the keys asked for");
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(pair.push.seen.try_recv().is_err());
    assert!(!delivered(&state_of(&pair.pc, &id)));
    assert_eq!(spools(&home), 1);
    assert!(peer(&home).push_registration.is_some());
    assert!(peer(&home).wake_tokens.is_empty());
    // The relay answers again, and the phone connects: the send is there for it.
    pair.keys.shut.store(false, Ordering::SeqCst);
    pair.phone.start().await;
    until(&pair.pc, &id, delivered).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_the_phone_forgets_it() {
    let pair = Asleep::new(2).await;
    let phone = peer(&pair.pc_home()).identity;
    pair.pc.remove_destination(&phone).await.unwrap();
    assert!(state(&pair.pc_home()).devices.is_empty());
}
