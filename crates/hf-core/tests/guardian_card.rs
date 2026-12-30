//! The card says who holds for others, the forecast offers them and a receiver acks them.
//! All three devices of `trio()` hold for others until one is switched off.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use common::fake_receiver;
use common::trio::{Trio, trio};
use hf_core::api::{Core, FileSource, Forecast, NoteInput, Settings};
use hf_core::control::{self, Reply};
use hf_core::state::{self, FileStore, State, Store};
use hf_core::vault::FileVault;
use hf_proto::identity::card::{Card, SignedCard};

const GUARDS: u64 = 16;

fn state_of(t: &Trio, name: &str) -> State {
    let home = t.homes.path().join(name);
    let vault = Arc::new(FileVault::new(home.join("master.key")));
    FileStore::new(home, vault).load().unwrap()
}

/// The card `b` holds of `a`.
fn card_of_a(t: &Trio) -> Card {
    let state = state_of(t, "b");
    let a = state.devices.iter().find(|d| d.name == "a").unwrap();
    let card = SignedCard::decode(&hex::decode(&a.card).unwrap()).unwrap();
    card.unverified().clone()
}

async fn until(done: impl Fn() -> bool) {
    let reached = async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let reached = tokio::time::timeout(Duration::from_mins(1), reached).await;
    assert!(reached.is_ok(), "did not happen");
}

/// Asks about a send to `c` until the first phrase is `key`.
async fn until_says(core: &Core, key: &str) -> Forecast {
    let asked = async {
        loop {
            let forecast = core.forecast("c", 1000).await.unwrap();
            if forecast.phrases[0].key == key {
                return forecast;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    let forecast = tokio::time::timeout(Duration::from_secs(20), asked).await;
    forecast.expect("the phrase within 20 s")
}

#[tokio::test(flavor = "multi_thread")]
async fn the_card_announces_the_guardian_and_stops_when_switched_off() {
    let t = trio().await;
    let before = card_of_a(&t);
    assert!(before.features.contains(&GUARDS));
    let said = before.guardian.unwrap();
    assert!(said.max_bytes <= 10 * 1024 * 1024 * 1024);
    assert_eq!(said.max_hold, 7 * 24 * 3600);
    t.a.start().await;
    t.b.start().await;
    let settings = Settings {
        guardian: false,
        ..t.a.settings()
    };
    t.a.set_settings(settings).await.unwrap();
    until(|| !card_of_a(&t).features.contains(&GUARDS)).await;
    assert_eq!(card_of_a(&t).guardian, None);
    t.a.stop().await;
    t.b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_forecast_for_an_off_pc_names_the_guardian() {
    let t = trio().await;
    t.a.start().await;
    t.b.start().await;
    let forecast = until_says(&t.a, "plan.held_by_guardian").await;
    let named = ("guardian".to_owned(), "b".to_owned());
    assert_eq!(forecast.phrases[0].params, [named]);
    t.a.stop().await;
    t.b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_guardian_that_is_off_is_not_offered() {
    let t = trio().await;
    t.a.start().await;
    t.b.start().await;
    until_says(&t.a, "plan.held_by_guardian").await;
    t.b.stop().await;
    until_says(&t.a, "plan.off_sent_when_on").await;
    t.a.stop().await;
}

/// `a` only listens on its mailbox here: each `ack` it gets from `c` must be of a send of `b`.
#[tokio::test(flavor = "multi_thread")]
async fn a_received_transfer_is_acked_to_the_guardians() {
    let t = trio().await;
    let (a, mut inbox) = fake_receiver(&t.homes.path().join("a")).await;
    t.b.start().await;
    t.c.start().await;
    let path = t.homes.path().join("file");
    std::fs::write(&path, "held").unwrap();
    let file = vec![FileSource::Path(path)];
    let file = t.b.send_files("c", file).await.unwrap();
    let text = NoteInput::Text("hi".into());
    let note = t.b.send_note("c", text).await.unwrap();
    let mut wanted = HashSet::from([file, note]);
    let c = state_of(&t, "c");
    let c = state::identity_key(&c).map(|key| hf_crypto::keys::Signer::public(&key));
    let c = c.unwrap();
    let acked = async {
        let mut bytes = Vec::new();
        while !wanted.is_empty() {
            let (_, n) = inbox.next(&mut bytes).await.unwrap();
            if n == 0
                && let Ok((from, Reply::Ack { transfer, .. })) =
                    control::open(&a, &bytes, state::now())
                && from == c
            {
                wanted.remove(&hex::encode(transfer));
            }
        }
    };
    let acked = tokio::time::timeout(Duration::from_mins(1), acked).await;
    assert!(acked.is_ok(), "not acked: {wanted:?}");
    inbox.close().await;
    t.b.stop().await;
    t.c.stop().await;
}
