//! A person's phone that slept while a PC was removed is woken to learn the new token (wire §3.5 rule 6), so
//! that days later it can still wake the phone that issued it.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[path = "common/sleeper.rs"]
mod sleeper;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::push::{Asleep, open, peer, state};
use common::{delivered, until};
use hf_core::api::{Core, FileSource, Platform, PushService, PushShown};
use hf_core::state::{self as core_state, Device, PairKind};
use hf_crypto::ids::device_id;
use hf_crypto::keys::Signer;
use hf_proto::identity::card::SignedCard;
use hf_transport_relay::{RelayConfig, RelaySender};
use sleeper::{eventually, invite, quick};

/// The phone, its PCs `pc`, about to be removed, and `office`, and the phone of a person.
struct Four {
    own: Asleep,
    person: Core,
}

fn identity(home: &Path) -> String {
    let key = core_state::identity_key(&state(home)).unwrap();
    hex::encode(key.public())
}

/// What `home` keeps of the device whose home is `of`.
fn entry(home: &Path, of: &Path) -> Device {
    let of = identity(of);
    let devices = state(home).devices.into_iter();
    let mut found = devices.filter(|d| d.identity == of);
    found.next().unwrap()
}

/// The card of `home` names its mailbox.
fn card(home: &Path) -> SignedCard {
    SignedCard::decode(&hex::decode(state(home).card.unwrap()).unwrap()).unwrap()
}

impl Four {
    fn home(&self, name: &str) -> PathBuf {
        self.own.homes.path().join(name)
    }

    /// All know each other's wake tokens and PCs, and the person's phone sleeps.
    async fn new() -> Four {
        let mut own = Asleep::with_guardian(1).await;
        let home = own.homes.path().join("person");
        let url = state(&own.pc_home()).relay.unwrap().url;
        let (person, mut steps) = open(&home, Platform::Android, &url).await;
        person
            .set_push_token(PushService::Fcm, "person-token", "project", false)
            .await
            .unwrap();
        person.start().await;
        own.phone.start().await;
        invite(&mut own, &person, &mut steps).await;
        let accept = |state: &mut core_state::State| state.devices[0].accepted = true;
        person.edit_state(accept).await.unwrap();
        person.stop().await;
        person.start().await;
        let t = Four { own, person };
        let (phone, person, office) = (t.home("phone"), t.home("person"), t.home("office"));
        eventually("the two phones do not know enough", || {
            let theirs = entry(&person, &phone);
            let told = &entry(&phone, &office).synced;
            !entry(&phone, &person).wake_tokens.is_empty()
                && !theirs.wake_tokens.is_empty()
                // Both PCs are listed: two cards.
                && theirs.guardians.len() > entry(&phone, &office).card.len() * 3 / 2
                && !told.is_empty()
        })
        .await;
        t.person.stop().await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        t
    }

    /// The notice `home` is rung with within `secs`; what rings another is passed over.
    async fn rung(&mut self, home: &str, secs: u64) -> Option<Vec<u8>> {
        let mailbox = card(&self.home(home)).unverified().relays[0].mailbox;
        let until = Instant::now() + Duration::from_secs(secs);
        while let Ok(Some(asked)) =
            tokio::time::timeout_at(until.into(), self.own.push.seen.recv()).await
        {
            if asked.mailbox == Some(mailbox) {
                return asked.notice;
            }
        }
        None
    }

    /// The user removes the PC `pc` on the phone; the token the person had until then.
    async fn remove_the_pc(&self) -> String {
        let old = entry(&self.home("phone"), &self.home("person")).issued;
        self.own.pc.stop().await;
        let gone = identity(&self.own.pc_home());
        self.own.phone.remove_destination(&gone).await.unwrap();
        old
    }

    /// A query for a wake token of the phone, asked of the office with `token` as the removed PC could.
    async fn office_answers(&self, token: &str) -> bool {
        let entry = card(&self.home("office")).unverified().relays[0].clone();
        let mut config = RelayConfig::new(entry.origin.clone(), entry.origin);
        config.dev = true;
        let relay = RelaySender::new(config).unwrap();
        let token = core_state::token(token).unwrap();
        let phone = core_state::identity_key(&state(&self.home("phone"))).unwrap();
        let about = device_id(&phone.public());
        let asked = relay.wake_token_query(&entry.mailbox, &token, &about);
        asked.await.unwrap().is_some()
    }
}

#[test]
fn a_person_who_slept_through_a_rotation_can_wake_the_phone_days_later() {
    let name = "a_person_who_slept_through_a_rotation_can_wake_the_phone_days_later";
    quick(name, days_later());
}

async fn days_later() {
    let mut t = Four::new().await;
    a_send_days_later(&mut t).await;
    only_who_is_still_a_contact_is_rung(&mut t).await;
}

/// The notice has the app look, with nothing that waits for the user.
async fn fetches_in_silence(person: &Core, notice: &[u8]) {
    let shown = person.on_push(notice).await;
    let fetches = matches!(
        shown,
        PushShown::Notice {
            count: 0,
            fetch: true,
            tap: false,
            mine: false,
            ..
        }
    );
    assert!(fetches, "{shown:?}");
}

async fn a_send_days_later(t: &mut Four) {
    while t.own.push.seen.try_recv().is_ok() {}
    let old = t.remove_the_pc().await;
    // As their app does when it is rung.
    if let Some(notice) = t.rung("person", 20).await {
        fetches_in_silence(&t.person, &notice).await;
        t.person.receive_now(20).await;
    }
    t.office_told().await;
    t.own.phone.stop().await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let id = t.send_days_later().await;
    if t.rung("phone", 30).await.is_some() {
        t.own.phone.start().await;
    }
    until(&t.person, &id, delivered).await;
    // What the removed PC has still gives it nothing.
    assert!(!t.office_answers(&old).await);
    t.person.stop().await;
    t.own.phone.stop().await;
    tokio::time::sleep(Duration::from_secs(1)).await;
}

impl Four {
    /// The office learns the new token whatever the person does.
    async fn office_told(&self) {
        let (phone, person, office) =
            (self.home("phone"), self.home("person"), self.home("office"));
        let relation = entry(&phone, &person).relation;
        eventually("the office was not told", || {
            let counter = entry(&phone, &person).sync_counter;
            entry(&phone, &office).synced.get(&relation) == Some(&counter)
        })
        .await;
    }

    /// The person sends the phone a file more than 24 hours later: the wake tokens they had are over.
    async fn send_days_later(&self) -> String {
        let over = |state: &mut core_state::State| state.devices[0].wake_tokens.clear();
        self.person.edit_state(over).await.unwrap();
        self.person.start().await;
        let file = self.home("late");
        std::fs::write(&file, "late").unwrap();
        let to = identity(&self.home("phone"));
        let files = vec![FileSource::Path(file)];
        self.person.send_files(&to, files).await.unwrap()
    }
}

/// A rotation not heard back yet, with the relation ended by the person and then not.
async fn only_who_is_still_a_contact_is_rung(t: &mut Four) {
    let person = identity(&t.home("person"));
    for ended in [true, false] {
        let edit = t.own.phone.edit_state(|state| {
            let mut devices = state.devices.iter_mut();
            let held = devices.find(|d| d.identity == person).unwrap();
            held.ended_by_peer = ended;
            held.rotate_acked = 0;
            held.rotate_rings = 0;
        });
        edit.await.unwrap();
        while t.own.push.seen.try_recv().is_ok() {}
        t.own.phone.start().await;
        assert_eq!(t.rung("person", 20).await.is_some(), !ended);
        t.own.phone.stop().await;
    }
}

/// Whether a sleeping person's phone on `platform` is rung for a new token within 15 s, and how many rings are
/// counted; `busy` when another wake a minute ago has no answer yet.
async fn rings_for_a_new_token(platform: Platform, busy: bool) -> (bool, u8) {
    let mut t = Asleep::between(1, Platform::Linux, platform).await;
    let home = t.pc_home();
    t.pc.stop().await;
    let edit = t.pc.edit_state(|state| {
        let person = &mut state.devices[0];
        person.kind = PairKind::Person;
        person.accepted = true;
        person.push_registration = None;
        person.issued_number = 5;
    });
    edit.await.unwrap();
    if busy {
        let wake = serde_json::json!({
            "peer": peer(&home).identity,
            "at": core_state::now() - 60,
            "tries": 1,
            "ok": true,
            "asks": 2,
        });
        let log = serde_json::json!({ "sends": { "another": wake }, "held": {} });
        std::fs::write(home.join("wakes.json"), log.to_string()).unwrap();
    }
    while t.push.seen.try_recv().is_ok() {}
    t.pc.start().await;
    let rung = tokio::time::timeout(Duration::from_secs(15), t.push.seen.recv()).await;
    t.pc.stop().await;
    (rung.is_ok(), peer(&home).rotate_rings)
}

#[test]
fn an_iphone_is_not_rung_for_a_new_token() {
    quick("an_iphone_is_not_rung_for_a_new_token", async {
        assert_eq!(
            rings_for_a_new_token(Platform::Ios, false).await,
            (false, 0)
        );
        assert!(rings_for_a_new_token(Platform::Android, false).await.0);
    });
}

#[test]
fn a_ring_held_back_for_another_is_not_counted() {
    quick("a_ring_held_back_for_another_is_not_counted", async {
        assert_eq!(
            rings_for_a_new_token(Platform::Android, true).await,
            (false, 0)
        );
    });
}
