//! Removing one of my devices rotates the tokens it knew (wire §3.5 rule 6): `a`, its PC `d` and
//! the person `b`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::time::Duration;

use common::people::{People, store, strangers};
use common::{CHILD, delivered, device, join_by_code, run_child, until};
use hf_core::api::{Core, FileSource, InviteBy, PairStart, PairingStep};
use hf_core::control::{self, Reply};
use hf_core::peer;
use hf_core::state::{self, Device, Secret, State, Store};
use hf_delivery::SendState;
use hf_proto::identity::card::SignedCard;
use hf_transport_relay::{RelayConfig, RelaySender};

/// `a` and `d` own each other and `b` is a person of `a`; all run, and `d` has the relation.
async fn fleet() -> (People, Core) {
    let mut t = strangers().await;
    let (d, mut d_steps) = device(&t.homes.path().join("d"), "d", &t.server.url).await;
    let start = PairStart::InvitePerson {
        by: InviteBy::Link,
        folder: None,
        name_hint: "b".into(),
    };
    let (id, link) = t.shown(start).await;
    let scanned = false;
    t.end(id, PairStart::JoinLink { link, scanned }, true).await;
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
    d.start().await;
    t.b.start().await;
    t.a.start().await;
    eventually("not shared", || {
        !peer_of(&t.state("a"), "d").synced.is_empty()
    })
    .await;
    (t, d)
}

fn peer_of(state: &State, name: &str) -> Device {
    let mut devices = state.devices.iter();
    devices.find(|d| d.name == name).unwrap().clone()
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

/// Whether `a`'s relay says it is on to whoever holds `token`.
async fn answers(t: &People, token: &str) -> bool {
    let card = t.state("a").card.unwrap();
    let card = SignedCard::decode(&hex::decode(card).unwrap()).unwrap();
    let entry = card.unverified().relays[0].clone();
    let mut config = RelayConfig::new(entry.origin.clone(), entry.origin);
    config.dev = true;
    let relay = RelaySender::new(config).unwrap();
    let token = state::token(token).unwrap();
    let presence = relay.presence(&entry.mailbox, &token).await;
    presence.unwrap().is_some()
}

async fn answered(t: &People, token: &str, wanted: bool) {
    let reached = async {
        while answers(t, token).await != wanted {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    let reached = tokio::time::timeout(Duration::from_secs(20), reached).await;
    assert!(reached.is_ok(), "answered: not {wanted}");
}

/// Whether what `d`, a stranger to `b`, says of a rotation opens there.
fn a_stranger_is_heard(t: &People) -> bool {
    let b = t.state("b");
    let card = SignedCard::decode(&hex::decode(b.card.as_deref().unwrap()).unwrap()).unwrap();
    let token = state::token(&peer_of(&b, "a").token).unwrap();
    let to = peer::Peer::of_card(&card, token, state::now()).unwrap();
    let reply = Reply::TokenRotate {
        relation: hex::decode(peer_of(&b, "a").relation)
            .unwrap()
            .try_into()
            .unwrap(),
        token: Secret::from(hex::encode([5; 16])),
        number: u64::MAX,
        envelope: [0; 16],
        hash: [0; 32],
    };
    let (_, bytes) = control::seal(&t.state("d"), &to, &reply, state::now()).unwrap();
    control::open(&b, &bytes, state::now()).is_ok()
}

#[test]
fn removing_a_pc_rotates_the_tokens_of_shared_relations() {
    let name = "removing_a_pc_rotates_the_tokens_of_shared_relations";
    if std::env::var(CHILD).is_err() {
        return run_child(name, &[(CHILD, "1"), ("HF_TEST_QUEUE_SECS", "1")]);
    }
    tokio::runtime::Runtime::new().unwrap().block_on(rotates());
}

async fn rotates() {
    let (t, d) = fleet().await;
    let old = peer_of(&t.state("b"), "a").token;
    assert!(answers(&t, &old).await);
    d.stop().await;
    let mut all = t.a.destinations().into_iter();
    let to = all.find(|d| d.name == "d").unwrap().id;
    t.a.remove_destination(&to).await.unwrap();
    eventually("the person was not told", || {
        peer_of(&t.state("b"), "a").token != old
    })
    .await;
    eventually("not heard back", || {
        let b = peer_of(&t.state("a"), "b");
        b.rotate_acked == b.issued_number
    })
    .await;
    let new = peer_of(&t.state("b"), "a").token;
    let kept = peer_of(&t.state("a"), "b");
    assert_eq!(new, kept.issued);
    assert_eq!(peer_of(&t.state("b"), "a").token_number, kept.issued_number);
    assert!(kept.old_issued.iter().all(|o| o.retired));
    // The removed PC has the old token: it learns nothing with it, the person goes on.
    answered(&t, &old, false).await;
    answered(&t, &new, true).await;
    assert!(!a_stranger_is_heard(&t));
    let file = t.homes.path().join("hello");
    std::fs::write(&file, "hello").unwrap();
    let to = t.b.destinations().remove(0).id;
    t.b.send_files(&to, vec![FileSource::Path(file)])
        .await
        .unwrap();
    let inbox = t.homes.path().join("a/inbox");
    let arrived = || {
        let dir = store(&t.homes.path().join("a")).load().unwrap();
        inbox
            .join(&peer_of(&dir, "b").inbox_dir)
            .join("hello")
            .exists()
    };
    eventually("the file did not arrive", arrived).await;
    t.a.stop().await;
    t.b.stop().await;
}

#[test]
fn the_old_token_is_not_served_while_the_person_is_off_and_nothing_is_lost() {
    let name = "the_old_token_is_not_served_while_the_person_is_off_and_nothing_is_lost";
    if std::env::var(CHILD).is_err() {
        return run_child(name, &[(CHILD, "1"), ("HF_TEST_QUEUE_SECS", "1")]);
    }
    tokio::runtime::Runtime::new().unwrap().block_on(away());
}

/// `b`, off, cannot have used the new one. Both answer nothing while `a` connects again.
async fn only_the_new_one_is_served(t: &People, old: &str) {
    let new = peer_of(&t.state("a"), "b").issued;
    assert_ne!(new, old);
    answered(t, &new, true).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(!answers(t, old).await, "the old token is served");
    assert!(answers(t, &new).await);
}

async fn away() {
    let (t, d) = fleet().await;
    let old = peer_of(&t.state("b"), "a").token;
    // One send in the middle of its way, and one that found nobody.
    let to = t.b.destinations().remove(0).id;
    let send = async |name: &str, bytes: usize| {
        let file = t.homes.path().join(name);
        std::fs::write(&file, vec![7; bytes]).unwrap();
        let files = vec![FileSource::Path(file)];
        t.b.send_files(&to, files).await.unwrap()
    };
    let big = send("big", 48 << 20).await;
    until(&t.b, &big, |s| {
        matches!(s, SendState::Sending(1..) | SendState::Delivered(_))
    })
    .await;
    t.a.stop().await;
    let small = send("small", 5).await;
    t.b.stop().await;
    t.a.start().await;
    d.stop().await;
    let mut all = t.a.destinations().into_iter();
    let gone = all.find(|d| d.name == "d").unwrap().id;
    t.a.remove_destination(&gone).await.unwrap();
    only_the_new_one_is_served(&t, &old).await;
    t.b.start().await;
    for id in [&small, &big] {
        until(&t.b, id, delivered).await;
    }
    answered(&t, &peer_of(&t.state("b"), "a").token, true).await;
    t.a.stop().await;
    t.b.stop().await;
}
