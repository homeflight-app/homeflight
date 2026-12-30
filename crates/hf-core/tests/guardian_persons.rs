//! A person learns which PC holds for them (wire §3.5 rule 2): the phone `a`, its PC `d` and the
//! person `b`.
#![cfg(feature = "iroh")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::time::Duration;

use common::people::{People, store};
use common::{CHILD, Restartable, Steps, device, join_by_code, options, run_child};
use hf_core::api::{Core, InviteBy, PairStart, PairingStep, Platform, RelayConfig};
use hf_core::control::{self, Reply};
use hf_core::state::{self, Device, State, Store};
use hf_core::{net, peer};
use hf_proto::identity::card::SignedCard;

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

fn peer_of(state: &State, name: &str) -> Device {
    let mut devices = state.devices.iter();
    devices.find(|d| d.name == name).unwrap().clone()
}

/// The identities of the PCs `b` was told hold for `a`.
fn listed(t: &People) -> Vec<Vec<u8>> {
    let kept = peer_of(&t.state("b"), "a").guardians;
    let Ok(bytes) = hex::decode(kept.as_str()) else {
        return Vec::new();
    };
    match hf_proto::control::Control::decode(&bytes) {
        Ok(hf_proto::control::Control::Guardians(list)) => {
            let cards = list.cards.iter();
            cards.map(|c| c.unverified().identity.to_vec()).collect()
        }
        _ => Vec::new(),
    }
}

fn identity_of(t: &People, name: &str) -> [u8; 32] {
    let state = t.state(name);
    hf_crypto::keys::Signer::public(&state::identity_key(&state).unwrap())
}

fn node_of(t: &People, name: &str) -> [u8; 32] {
    let card = t.state(name).card.unwrap();
    let card = SignedCard::decode(&hex::decode(card).unwrap()).unwrap();
    card.unverified().iroh.node_id
}

async fn eventually(what: &str, done: impl Fn() -> bool) {
    let reached = async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let reached = tokio::time::timeout(Duration::from_secs(40), reached).await;
    assert!(reached.is_ok(), "{what}");
}

fn allows(state: &State, node: [u8; 32]) -> bool {
    net::allowed(state).iter().any(|id| *id.as_bytes() == node)
}

/// What `from` seals to `to`, a peer it knows only by `card`, opened by `to`.
fn said(t: &People, from: &str, card: &str, token: &str, to: &str, reply: &Reply) -> bool {
    let card = SignedCard::decode(&hex::decode(card).unwrap()).unwrap();
    let token = state::token(token).unwrap();
    let peer = peer::Peer::of_card(&card, token, state::now()).unwrap();
    let (_, bytes) = control::seal(&t.state(from), &peer, reply, state::now()).unwrap();
    control::open(&t.state(to), &bytes, state::now()).is_ok()
}

/// What the person and the PC, which never paired, may say to each other.
fn they_hear_each_other(t: &People) {
    let (b, d) = (t.state("b"), t.state("d"));
    let a = peer_of(&b, "a");
    let shared = d.shared.first().unwrap();
    let pc = peer_of(&t.state("a"), "d").card;
    assert!(allows(&b, node_of(t, "d")));
    assert!(allows(&d, node_of(t, "b")));
    let decline = Reply::Decline {
        transfer: [7; 16],
        reason: 2,
    };
    let ack = Reply::Ack {
        transfer: [7; 16],
        manifest_hash: [8; 32],
    };
    let cancel = Reply::Cancel { transfer: [7; 16] };
    let person = shared.card.as_str();
    let to_person = shared.token_to_peer.as_str();
    assert!(said(t, "d", person, to_person, "b", &decline));
    // The PC says so that it keeps a hold (wire.md §5.2 rule 8), and nothing else of a person's.
    assert!(said(t, "d", person, to_person, "b", &ack));
    let folders = Reply::Folders(hf_proto::control::Folders::default());
    assert!(!said(t, "d", person, to_person, "b", &folders));
    assert!(said(t, "b", &pc, &a.token, "d", &ack));
    assert!(!said(t, "b", &pc, &a.token, "d", &decline));
    // `open` never takes a `cancel`: its own lookup does.
    let card = SignedCard::decode(&hex::decode(&pc).unwrap()).unwrap();
    let token = state::token(&a.token).unwrap();
    let peer = peer::Peer::of_card(&card, token, state::now()).unwrap();
    assert!(control::seal(&b, &peer, &cancel, state::now()).is_ok());
}

#[test]
fn a_person_is_told_the_pc_of_the_phone_and_never_sends_to_it() {
    let name = "a_person_is_told_the_pc_of_the_phone_and_never_sends_to_it";
    if std::env::var(CHILD).is_err() {
        return run_child(name, &[(CHILD, "1"), ("HF_TEST_QUEUE_SECS", "1")]);
    }
    tokio::runtime::Runtime::new().unwrap().block_on(told());
}

async fn told() {
    let (t, d) = fleet().await;
    d.start().await;
    t.b.start().await;
    t.a.start().await;
    let pc = identity_of(&t, "d").to_vec();
    eventually("not told", || listed(&t) == [pc.clone()]).await;
    // The listed PC is no device and no destination.
    assert_eq!(t.state("b").devices.len(), 1);
    let names: Vec<_> = t.b.destinations().into_iter().map(|d| d.name).collect();
    assert_eq!(names, ["a"]);
    they_hear_each_other(&t);
    // The last PC removed: the empty list goes.
    let mut all = t.a.destinations().into_iter();
    let to = all.find(|d| d.name == "d").unwrap().id;
    t.a.remove_destination(&to).await.unwrap();
    eventually("the empty list did not arrive", || listed(&t).is_empty()).await;
    assert!(!allows(&t.state("b"), node_of(&t, "d")));
    let home = t.homes.path().join("b");
    assert!(store(&home).load().is_ok());
    t.a.stop().await;
    t.b.stop().await;
    d.stop().await;
}
