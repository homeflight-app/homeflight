//! A sleeping phone, its PC and a person: the phone invited the person, shared them with the PC and
//! told them the PC holds for it.
#![allow(dead_code)]

use std::time::Duration;

use hf_core::api::{Core, InviteBy, PairStart, PairingStep, Platform};
use hf_core::state::{Device, State};
use hf_crypto::ids::device_id;
use hf_crypto::keys::Signer;
use hf_proto::common::{Id16, PublicKey};
use hf_proto::identity::card::SignedCard;
use hf_transport_relay::{RelayConfig, RelaySender};

use crate::common::push::{Asleep, open, state};
use crate::common::{CHILD, Steps, run_child};

/// Runs `test` in a process of its own, where the PC's wait and the queue's waits are a second.
pub fn quick(name: &str, test: impl Future<Output = ()>) {
    if std::env::var(CHILD).is_err() {
        let env = [
            (CHILD, "1"),
            ("HF_TEST_QUEUE_SECS", "1"),
            ("HF_TEST_GATE_SECS", "1"),
        ];
        return run_child(name, &env);
    }
    tokio::runtime::Runtime::new().unwrap().block_on(test);
}

/// Waits until `done`, at most a minute.
pub async fn eventually(what: &str, done: impl Fn() -> bool) {
    let reached = async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    let reached = tokio::time::timeout(Duration::from_mins(1), reached).await;
    assert!(reached.is_ok(), "{what}");
}

/// The phone invites the person, who joins; both say yes.
pub async fn invite(asleep: &mut Asleep, person: &Core, person_steps: &mut Steps) {
    let start = PairStart::InvitePerson {
        by: InviteBy::Link,
        folder: None,
        name_hint: "person".into(),
    };
    let invited = asleep.phone.pair_start(start).await.unwrap();
    let link = loop {
        if let PairingStep::ShowLink(link) = asleep.phone_steps.next().await {
            break link;
        }
    };
    let scanned = false;
    let join = PairStart::JoinLink { link, scanned };
    let joined = person.pair_start(join).await.unwrap();
    for steps in [&mut asleep.phone_steps, &mut *person_steps] {
        while !matches!(steps.next().await, PairingStep::Emojis { .. }) {}
    }
    asleep.phone.pair_confirm(&invited, true);
    person.pair_confirm(&joined, true);
    for steps in [&mut asleep.phone_steps, person_steps] {
        while !matches!(steps.next().await, PairingStep::Paired { .. }) {}
    }
}

pub struct Sleeper {
    pub asleep: Asleep,
    pub person: Core,
    pub person_steps: Steps,
}

impl Sleeper {
    /// The PC is on and the phone is off.
    pub async fn new() -> Sleeper {
        let mut asleep = Asleep::new(1).await;
        let home = asleep.homes.path().join("person");
        let url = state(&asleep.pc_home()).relay.unwrap().url;
        let (person, mut person_steps) = open(&home, Platform::Linux, &url).await;
        person.start().await;
        asleep.phone.start().await;
        invite(&mut asleep, &person, &mut person_steps).await;
        let sleeper = Sleeper {
            asleep,
            person,
            person_steps,
        };
        let told = async {
            while sleeper.phone_entry().guardians.is_empty() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        };
        let told = tokio::time::timeout(Duration::from_mins(1), told).await;
        told.expect("the person is told of the PC");
        sleeper.accept_the_phone().await;
        sleeper.asleep.phone.stop().await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        sleeper
    }

    /// The person takes the phone's sends too, as after a first send of theirs: before that no wake
    /// token passes either way.
    async fn accept_the_phone(&self) {
        self.change_person(|state| state.devices[0].accepted = true)
            .await;
    }

    /// Changes what the person has saved, while their service is stopped.
    pub async fn change_person(&self, change: impl FnOnce(&mut State) + Send) {
        self.person.stop().await;
        // Under the core's lock all the same: what it spawned may still save.
        self.person.edit_state(change).await.unwrap();
        self.person.start().await;
    }

    pub fn person_state(&self) -> State {
        state(&self.asleep.homes.path().join("person"))
    }

    fn phone_state(&self) -> State {
        state(&self.asleep.homes.path().join("phone"))
    }

    /// The person's entry of the phone.
    pub fn phone_entry(&self) -> Device {
        self.person_state().devices.remove(0)
    }

    pub fn phone_identity(&self) -> PublicKey {
        let key = hf_core::state::identity_key(&self.phone_state()).unwrap();
        key.public()
    }

    pub fn pc_identity(&self) -> PublicKey {
        let key = hf_core::state::identity_key(&state(&self.asleep.pc_home())).unwrap();
        key.public()
    }

    /// What the person asks the PC with.
    pub fn asker(&self) -> Asker {
        let held = self.phone_state().devices;
        let pc = held
            .iter()
            .find(|d| d.identity == hex::encode(self.pc_identity()));
        let card = SignedCard::decode(&hex::decode(&pc.unwrap().card).unwrap()).unwrap();
        let entry = card.unverified().relays[0].clone();
        let mut config = RelayConfig::new(entry.origin.clone(), entry.origin);
        config.dev = true;
        let token = hex::decode(self.phone_entry().token).unwrap();
        Asker {
            relay: RelaySender::new(config).unwrap(),
            mailbox: entry.mailbox,
            token: token.try_into().unwrap(),
            about: device_id(&self.phone_identity()),
        }
    }
}

/// The person's queries to the PC about the phone.
pub struct Asker {
    pub relay: RelaySender,
    pub mailbox: Id16,
    pub token: [u8; 16],
    pub about: Id16,
}

impl Asker {
    pub async fn wake(&self, about: &Id16) -> Option<Vec<u8>> {
        let asked = self
            .relay
            .wake_token_query(&self.mailbox, &self.token, about);
        asked.await.unwrap()
    }

    pub async fn card(&self, about: &Id16) -> Option<Vec<u8>> {
        let asked = self.relay.card_query(&self.mailbox, &self.token, about);
        asked.await.unwrap()
    }

    /// Until the PC registered the token.
    pub async fn pc_is_live(&self) {
        let up = async {
            loop {
                let seen = self.relay.presence(&self.mailbox, &self.token).await;
                if seen.unwrap().is_some() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        };
        let up = tokio::time::timeout(Duration::from_secs(30), up).await;
        up.expect("the PC registers the shared token");
    }
}
