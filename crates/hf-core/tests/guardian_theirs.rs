//! A send to a person whose phone is off goes to the PC they listed (wire §5.2 rule 1(b)): the phone
//! `a`, its PC `d` and the sender `b`.
#![cfg(feature = "iroh")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use common::people::{People, store};
use common::{
    CHILD, Restartable, Steps, device, join_by_code, options, run_child, spools, state_of, until,
};
use hf_core::api::{Core, FileSource, InviteBy, PairStart, PairingStep, Platform, RelayConfig};
use hf_core::state::Store;
use hf_delivery::SendState;

/// Runs `test` in a process of its own, where the queue and the wait for shared tokens are short.
fn child(name: &str, test: impl Future<Output = ()>) {
    if std::env::var(CHILD).is_err() {
        let envs = [
            (CHILD, "1"),
            ("HF_TEST_QUEUE_SECS", "1"),
            ("HF_TEST_GATE_SECS", "1"),
            ("HF_TEST_STALL_SECS", "15"),
        ];
        return run_child(name, &envs);
    }
    tokio::runtime::Runtime::new().unwrap().block_on(test);
}

/// [`device`] for an Android phone.
async fn phone(t: &tempfile::TempDir, url: &str) -> (Core, Steps) {
    let (mut options, steps) = options(&t.path().join("a"));
    options.platform = Platform::Android;
    let core = Core::open(options).unwrap();
    core.set_name("a").await.unwrap();
    let relay = RelayConfig {
        url: url.to_owned(),
        dev: true,
        pin_cert: None,
        iroh_relay: None,
        iroh_pin_cert: None,
    };
    core.set_relay(relay).await.unwrap();
    (core, steps)
}

/// The phone `a` accepts `b`, and owns the PC `d`.
async fn fleet() -> (People, Core) {
    let server = Restartable::start();
    let homes = tempfile::TempDir::new().unwrap();
    let (a, a_steps) = phone(&homes, &server.url).await;
    let (b, b_steps) = device(&homes.path().join("b"), "b", &server.url).await;
    let mut t = People {
        a,
        b,
        a_steps,
        b_steps,
        homes,
        server,
    };
    let start = PairStart::InvitePerson {
        by: InviteBy::Link,
        folder: None,
        name_hint: "b".into(),
    };
    let (id, link) = t.shown(start).await;
    let scanned = false;
    t.end(id, PairStart::JoinLink { link, scanned }, true).await;
    let (d, mut d_steps) = device(&t.homes.path().join("d"), "d", &t.server.url).await;
    let (a_id, d_id) = join_by_code(&t.a, &mut t.a_steps, &d).await;
    let sides = [(&t.a, a_id, &mut t.a_steps), (&d, d_id, &mut d_steps)];
    for (core, id, steps) in sides {
        let step = steps.next().await;
        assert!(matches!(step, PairingStep::Emojis { .. }), "{step:?}");
        core.pair_confirm(&id, true);
    }
    for steps in [&mut t.a_steps, &mut d_steps] {
        let step = steps.next().await;
        assert!(matches!(step, PairingStep::Paired { .. }), "{step:?}");
    }
    (t, d)
}

async fn eventually(what: &str, done: impl Fn() -> bool) {
    let reached = async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    let reached = tokio::time::timeout(Duration::from_mins(1), reached).await;
    assert!(reached.is_ok(), "{what}");
}

/// Starts the three until `b` knows the PC of `a`, then stops the phone.
async fn phone_off() -> (People, Core) {
    let (t, d) = fleet().await;
    d.start().await;
    t.b.start().await;
    t.a.start().await;
    eventually("not told", || {
        let devices = t.state("b").devices;
        devices.iter().any(|d| !d.guardians.is_empty())
    })
    .await;
    t.a.stop().await;
    (t, d)
}

/// Waits until the forecast of `b` names the computer of `a`.
async fn offered(t: &People) {
    let to = t.b.destinations().remove(0).id;
    let asked = async {
        loop {
            let phrase = t.b.forecast(&to, 9).await.unwrap().phrases.remove(0);
            if phrase.key == "plan.held_by_their_pc" {
                assert_eq!(phrase.params, [("name".to_owned(), "a".to_owned())]);
                return;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    };
    let asked = tokio::time::timeout(Duration::from_secs(40), asked).await;
    asked.expect("the computer of `a` within 40 s");
}

async fn send(t: &People) -> String {
    let path = t.homes.path().join("file");
    fs::write(&path, [7; 9]).unwrap();
    let files = vec![FileSource::Path(path)];
    t.b.send_files("a", files).await.unwrap()
}

fn hold(t: &People, id: &str) -> PathBuf {
    t.homes.path().join("d").join("held").join(id)
}

/// `b` sends to the sleeping phone and `d` keeps it.
async fn held() -> (People, Core, String) {
    let (t, d) = phone_off().await;
    offered(&t).await;
    let id = send(&t).await;
    until(&t.b, &id, |s| *s == SendState::HeldBy("d".into())).await;
    assert!(hold(&t, &id).exists());
    (t, d, id)
}

#[test]
fn the_forecast_names_the_persons_computer() {
    child("the_forecast_names_the_persons_computer", async {
        let (t, d) = phone_off().await;
        offered(&t).await;
        t.b.stop().await;
        d.stop().await;
    });
}

#[test]
fn a_send_to_a_sleeping_phone_is_held_by_its_owners_pc() {
    child(
        "a_send_to_a_sleeping_phone_is_held_by_its_owners_pc",
        async {
            let (t, d, id) = held().await;
            let listed = store(&t.homes.path().join("b")).load().unwrap().devices;
            assert_eq!(listed.len(), 1, "the PC became a device");
            assert_eq!(spools(&t.homes.path().join("b")), 1);
            // Cancelled, the PC empties.
            t.b.cancel(&id).await.unwrap();
            eventually("still held", || !hold(&t, &id).exists()).await;
            assert!(matches!(state_of(&t.b, &id), SendState::Cancelled(_)));
            t.b.stop().await;
            d.stop().await;
        },
    );
}

#[test]
fn removing_the_person_empties_their_pc() {
    child("removing_the_person_empties_their_pc", async {
        let (t, d, id) = held().await;
        let to = t.b.destinations().remove(0).id;
        t.b.remove_destination(&to).await.unwrap();
        assert!(matches!(state_of(&t.b, &id), SendState::Cancelled(_)));
        eventually("still held", || !hold(&t, &id).exists()).await;
        t.b.stop().await;
        d.stop().await;
    });
}

#[test]
fn it_is_delivered_when_the_phone_starts() {
    child("it_is_delivered_when_the_phone_starts", async {
        let (t, d, id) = held().await;
        // From here on only the PC has it to give.
        t.b.stop().await;
        t.a.start().await;
        eventually("did not arrive", || !t.a.transfers().is_empty()).await;
        eventually("still held", || !hold(&t, &id).exists()).await;
        t.b.start().await;
        until(&t.b, &id, common::delivered).await;
        for core in [&t.a, &t.b, &d] {
            core.stop().await;
        }
    });
}

/// Neither the phone's `ack` nor another one reaches the sender: only the PC can tell it.
#[test]
fn the_pc_tells_a_sender_that_was_off() {
    child("the_pc_tells_a_sender_that_was_off", async {
        let (t, d, id) = held().await;
        t.b.stop().await;
        t.a.start().await;
        eventually("did not arrive", || !t.a.transfers().is_empty()).await;
        eventually("still held", || !hold(&t, &id).exists()).await;
        // The phone's own is given up.
        tokio::time::sleep(Duration::from_secs(40)).await;
        t.a.stop().await;
        t.b.start().await;
        until(&t.b, &id, common::delivered).await;
        t.b.stop().await;
        d.stop().await;
    });
}

/// The phone removes a person: its PC forgets the receipt that waits for them.
#[test]
fn removing_the_person_empties_what_their_pc_owes() {
    child("removing_the_person_empties_what_their_pc_owes", async {
        let (t, d, _) = held().await;
        t.b.stop().await;
        let b = hf_core::state::identity_key(&t.state("b")).unwrap();
        let b = hex::encode(hf_crypto::keys::Signer::public(&b));
        let list = t.homes.path().join("d").join("owed.json");
        let owes = || fs::read_to_string(&list).is_ok_and(|list| list.contains(&b));
        t.a.start().await;
        eventually("no receipt", owes).await;
        let gone = t.a.destinations().into_iter().find(|x| x.name == "b");
        t.a.remove_destination(&gone.unwrap().id).await.unwrap();
        eventually("still there", || !owes()).await;
        t.a.stop().await;
        d.stop().await;
    });
}
