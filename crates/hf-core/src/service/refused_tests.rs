//! What a paired device says that this one must not keep: a shared relation, a new token and a list of
//! guardians from whom it is not theirs to say.

#![cfg(feature = "iroh")]
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use hf_proto::common::PublicKey;
use tokio::sync::mpsc::unbounded_channel;

use crate::api::Core;
use crate::control::Reply;
use crate::replies::{Answer, Replier};
use crate::service::links::Endpoint;
use crate::state::{Device, PairKind, Secret, SharedRelation, State, Store};

const PHONE: [u8; 32] = [1; 32];
const ANA: [u8; 32] = [2; 32];
const ENDED: [u8; 32] = [3; 32];
const STRANGER: [u8; 32] = [4; 32];

struct Quiet;

impl crate::api::EventSink for Quiet {
    fn on_event(&self, _: crate::api::Event) {}
}

fn device(identity: PublicKey, kind: PairKind, relation: u8) -> Device {
    Device {
        identity: hex::encode(identity),
        kind,
        relation: hex::encode([relation; 16]),
        ..Device::default()
    }
}

/// A home with its own phone, the person Ana and one who ended the relation.
fn core(home: &std::path::Path) -> Core {
    let core = Core::open(crate::api::Options {
        home: home.to_owned(),
        platform: crate::api::Platform::Linux,
        vault: Arc::new(crate::vault::FileVault::new(home.join("master.key"))),
        events: Arc::new(Quiet),
        inbox: home.join("inbox"),
        surface: Arc::new(crate::api::NoSurface),
    })
    .unwrap();
    let mut state = core.inner.store.load().unwrap();
    let mut ended = device(ENDED, PairKind::Person, 3);
    ended.ended_by_peer = true;
    state.devices = vec![
        device(PHONE, PairKind::Own, 1),
        device(ANA, PairKind::Person, 2),
        ended,
    ];
    core.inner.store.save(&state).unwrap();
    core
}

fn load(core: &Core) -> State {
    core.inner.store.load().unwrap()
}

async fn endpoint() -> Endpoint {
    let key = iroh::SecretKey::from_bytes(&[9; 32]);
    let allow = hf_transport_iroh::Allow(Arc::new(|_| false));
    let mut config = hf_transport_iroh::Config::new(key, allow);
    (config.mdns, config.port_mapping) = (false, false);
    Arc::new(
        hf_transport_iroh::IrohTransport::bind(config)
            .await
            .unwrap(),
    )
}

fn shared(from: PublicKey, id: u8) -> SharedRelation {
    SharedRelation {
        from: hex::encode(from),
        relation: [id; 16],
        card: Secret::from("c4".to_owned()),
        active: true,
        counter: 5,
        ..SharedRelation::default()
    }
}

/// Hands `new` over as `receive` does; whether an `ack` was posted for it.
async fn acked(core: &Core, direct: &Endpoint, new: SharedRelation) -> bool {
    let (messages, _heard) = unbounded_channel();
    let replier = Replier::new(load(core), Arc::clone(direct), None, messages);
    let answer = Answer {
        to: PHONE,
        pipe: false,
        reply: Reply::Ack {
            transfer: [0; 16],
            manifest_hash: [0; 32],
        },
    };
    core.clone()
        .take_relation(new, answer, replier.clone())
        .await;
    // A posted answer holds its turn until it runs, and nothing was awaited since.
    !replier.idle()
}

#[tokio::test]
async fn a_shared_relation_that_is_dropped_or_does_not_fit_changes_nothing_and_is_not_acked() {
    let tmp = tempfile::TempDir::new().unwrap();
    let core = core(tmp.path());
    let direct = endpoint().await;
    assert!(acked(&core, &direct, shared(PHONE, 1)).await);
    assert_eq!(load(&core).shared.len(), 1);
    // A person shares nothing with this device, nor does someone unknown.
    for from in [ANA, STRANGER] {
        assert!(!acked(&core, &direct, shared(from, 2)).await);
    }
    let mut state = load(&core);
    assert_eq!(state.shared.len(), 1);
    for id in 10..73 {
        state.shared.push(shared(PHONE, id));
    }
    core.inner.store.save(&state).unwrap();
    assert!(!acked(&core, &direct, shared(PHONE, 100)).await, "full");
    let held = load(&core).shared;
    assert_eq!(held.len(), 64);
    assert!(held.iter().all(|s| s.relation != [100; 16]));
    direct.close().await;
}

fn rotation(relation: u8) -> Reply {
    Reply::TokenRotate {
        relation: [relation; 16],
        token: Secret::from(hex::encode([7; 16])),
        number: 9,
        envelope: [0; 16],
        hash: [0; 32],
    }
}

fn tokens(core: &Core) -> Vec<String> {
    load(core).devices.iter().map(|d| d.token.clone()).collect()
}

#[tokio::test]
async fn a_rotation_from_who_may_not_say_it_is_ignored() {
    let tmp = tempfile::TempDir::new().unwrap();
    let core = core(tmp.path());
    let before = tokens(&core);
    // Unknown; ended; an own device; a person, about another's relation.
    for (from, relation) in [(STRANGER, 2), (ENDED, 3), (PHONE, 1), (ANA, 3)] {
        core.clone().take_rotation(from, rotation(relation)).await;
        assert_eq!(tokens(&core), before, "{from:?} {relation}");
    }
    core.clone().take_rotation(ANA, rotation(2)).await;
    assert_eq!(tokens(&core)[1], hex::encode([7; 16]));
}

fn guardians() -> Secret {
    let list = hf_proto::control::Guardians {
        issued: 5,
        ..hf_proto::control::Guardians::default()
    };
    Secret::from(hex::encode(list.encode()))
}

fn lists(core: &Core) -> Vec<bool> {
    load(core)
        .devices
        .iter()
        .map(|d| !d.guardians.is_empty())
        .collect()
}

#[tokio::test]
async fn a_guardians_list_from_who_may_not_say_it_or_that_does_not_read_is_not_kept() {
    let tmp = tempfile::TempDir::new().unwrap();
    let core = core(tmp.path());
    for from in [STRANGER, ENDED, PHONE] {
        core.clone().take_guardians(from, guardians()).await;
    }
    for text in ["", "zz", "00"] {
        let text = Secret::from(text.to_owned());
        core.clone().take_guardians(ANA, text).await;
    }
    assert_eq!(lists(&core), [false, false, false]);
    core.clone().take_guardians(ANA, guardians()).await;
    assert_eq!(lists(&core), [false, true, false]);
}
