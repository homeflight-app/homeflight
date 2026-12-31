//! A control whose sender was told that it arrived, while the round that takes it ends, is not lost.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use common::people::store;
use common::{device, join_by_code};
use hf_core::api::PairingStep;
use hf_core::report::Report;
use hf_core::state::{self, State, Store};
use hf_proto::identity::card::SignedCard;
use hf_transport_relay::{RelayConfig, RelaySender};

const TIMES: u8 = 20;

/// Holds the loop of the core that reports to it from when it says something until it is let go.
#[derive(Default, Clone)]
struct Gate {
    held: Arc<AtomicBool>,
    go: Arc<AtomicBool>,
}

impl Report for Gate {
    fn say(&self, line: &str) {
        if line.starts_with("transfer discarded") {
            self.held.store(true, Ordering::SeqCst);
            // Lets the other tasks of this thread go on elsewhere: one of them may hold what `add_folder` waits for.
            tokio::task::block_in_place(|| {
                while !self.go.swap(false, Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
            });
        }
    }

    fn result(&self, _value: &serde_json::Value, _text: &str) {}
}

async fn within(secs: u64, done: impl Fn() -> bool) -> bool {
    let reached = async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let limit = Duration::from_secs(secs);
    tokio::time::timeout(limit, reached).await.is_ok()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_card_told_while_the_round_restarts_is_kept() {
    let homes = tempfile::TempDir::new().unwrap();
    let server = common::Restartable::start();
    let (a, mut a_steps) = device(&homes.path().join("a"), "a", &server.url).await;
    let (b, mut b_steps) = device(&homes.path().join("b"), "b", &server.url).await;
    let (a_id, b_id) = join_by_code(&a, &mut a_steps, &b).await;
    for (core, id, steps) in [(&a, a_id, &mut a_steps), (&b, b_id, &mut b_steps)] {
        while !matches!(steps.next().await, PairingStep::Emojis { .. }) {}
        core.pair_confirm(&id, true);
    }
    for steps in [&mut a_steps, &mut b_steps] {
        let step = steps.next().await;
        assert!(matches!(step, PairingStep::Paired { .. }), "{step:?}");
    }
    let gate = Gate::default();
    let (core, report) = (b.clone(), gate.clone());
    let receiving = tokio::spawn(async move { core.receive(&report, false).await });
    a.start().await;
    let [of_a, of_b] = ["a", "b"].map(|name| store(&homes.path().join(name)));
    let mut config = RelayConfig::new(server.url.clone(), server.url.clone());
    config.dev = true;
    let relay = RelaySender::new(config).unwrap();
    let (mut went, mut lost) = (0, Vec::new());
    for time in 1..=TIMES {
        // A put that failed may have arrived all the same: the loop is held then, and takes no other.
        while !put_broken(&relay, &of_a.load().unwrap(), time).await
            && !gate.held.load(Ordering::SeqCst)
        {}
        let held = within(20, || gate.held.swap(false, Ordering::SeqCst)).await;
        assert!(held, "the loop is not held");
        // It goes by the direct path, which says yes by itself; and `b`'s round has to restart.
        let name = format!("a{time}");
        a.set_name(&name).await.unwrap();
        let told = within(20, || told(&of_a.load().unwrap())).await;
        let path = homes.path().join(&name);
        std::fs::create_dir(&path).unwrap();
        b.add_folder(path, &name).await.unwrap();
        gate.go.store(true, Ordering::SeqCst);
        // One that is not told is sent again; here only what was told counts.
        if !told {
            continue;
        }
        went += 1;
        if !within(3, || of_b.load().unwrap().devices[0].name == name).await {
            lost.push(time);
        }
    }
    a.stop().await;
    receiving.abort();
    assert!(went > TIMES / 2, "only {went} cards went");
    assert!(lost.is_empty(), "told and lost: {lost:?}");
}

/// Whether `a` takes its newest card for told.
fn told(a: &State) -> bool {
    let card = SignedCard::decode(&hex::decode(a.card.as_deref().unwrap()).unwrap()).unwrap();
    a.devices[0].card_told == card.unverified().seq
}

/// Puts a head that is none in `b`'s pipe; whether the relay said that it arrived.
async fn put_broken(relay: &RelaySender, a: &State, id: u8) -> bool {
    let of_b = SignedCard::decode(&hex::decode(&a.devices[0].card).unwrap()).unwrap();
    let mailbox = of_b.unverified().relays[0].mailbox;
    let token = state::token(&a.devices[0].token).unwrap();
    let (id, body) = ([id; 16], std::io::Cursor::new(vec![0; 10]));
    let sent = relay.send_object(&mailbox, &id, 0, &token, 10, body);
    sent.await.is_ok()
}
