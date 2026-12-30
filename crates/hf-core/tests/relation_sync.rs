//! My devices share my person relations (wire §3.5 rule 4): the phone `a`, its PC `d` and the person `b`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::io::Cursor;
use std::time::{Duration, Instant};

use common::people::{People, strangers};
use common::{CHILD, Steps, device, fake_receiver, join_by_code, run_child};
use hf_core::api::{Core, Event, FileSource, InviteBy, PairStart, PairingStep};
use hf_core::state::{Device, SharedRelation, State};
use hf_proto::common::Id16;
use hf_proto::identity::card::SignedCard;
use hf_transport_relay::{RelayConfig, RelaySender};

struct Fleet {
    t: People,
    d: Core,
    d_steps: Steps,
}

/// `a` and `d` own each other; `b` opened `a`'s invitation, so `a` accepts them. Nothing runs.
async fn fleet() -> Fleet {
    let mut t = strangers().await;
    let (d, d_steps) = device(&t.homes.path().join("d"), "d", &t.server.url).await;
    invite_person(&mut t).await;
    let mut f = Fleet { t, d, d_steps };
    pair_pc(&mut f).await;
    f
}

async fn invite_person(t: &mut People) {
    let start = PairStart::InvitePerson {
        by: InviteBy::Link,
        folder: None,
        name_hint: "b".into(),
    };
    let (id, link) = t.shown(start).await;
    let scanned = false;
    t.end(id, PairStart::JoinLink { link, scanned }, true).await;
}

async fn pair_pc(f: &mut Fleet) {
    let (a_id, d_id) = join_by_code(&f.t.a, &mut f.t.a_steps, &f.d).await;
    let sides = [
        (&f.t.a, a_id, &mut f.t.a_steps),
        (&f.d, d_id, &mut f.d_steps),
    ];
    for (core, id, steps) in sides {
        let step = steps.next().await;
        assert!(matches!(step, PairingStep::Emojis { .. }), "{step:?}");
        core.pair_confirm(&id, true);
    }
    for steps in [&mut f.t.a_steps, &mut f.d_steps] {
        let step = steps.next().await;
        assert!(matches!(step, PairingStep::Paired { .. }), "{step:?}");
    }
}

impl Fleet {
    fn state(&self, name: &str) -> State {
        self.t.state(name)
    }

    fn asker(&self) -> Asker {
        let held = self.peer("a", "d");
        let card = SignedCard::decode(&hex::decode(held.card).unwrap()).unwrap();
        let entry = card.unverified().relays[0].clone();
        let mut config = RelayConfig::new(entry.origin.clone(), entry.origin);
        config.dev = true;
        let token = hex::decode(self.peer("a", "b").issued).unwrap();
        Asker {
            relay: RelaySender::new(config).unwrap(),
            mailbox: entry.mailbox,
            token: token.try_into().unwrap(),
        }
    }

    /// The device `name` of the home `of`.
    fn peer(&self, of: &str, name: &str) -> Device {
        let mut devices = self.state(of).devices.into_iter();
        devices.find(|d| d.name == name).unwrap()
    }

    /// What `d` holds of the relation.
    fn shared(&self) -> Option<SharedRelation> {
        self.state("d").shared.first().cloned()
    }

    /// What `d` acknowledged of the relation with `b`.
    fn synced(&self) -> Option<u64> {
        let relation = self.peer("a", "b").relation;
        self.peer("a", "d").synced.get(&relation).copied()
    }

    async fn start(&self) {
        self.d.start().await;
        self.t.b.start().await;
        self.t.a.start().await;
    }

    async fn stop(&self) {
        self.t.a.stop().await;
        self.t.b.stop().await;
        self.d.stop().await;
    }

    async fn remove_person(&self) {
        let mut all = self.t.a.destinations().into_iter();
        let to = all.find(|d| d.name == "b").unwrap().id;
        self.t.a.remove_destination(&to).await.unwrap();
    }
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

/// Runs `test` in a process of its own, where the queue's waits start at a second.
fn retried(name: &str, test: impl Future<Output = ()>) {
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

#[test]
fn a_phones_person_reaches_its_pc() {
    retried("a_phones_person_reaches_its_pc", reaches_its_pc());
}

async fn reaches_its_pc() {
    let f = fleet().await;
    let asker = f.asker();
    f.t.a.start().await;
    f.t.b.start().await;
    assert_eq!(f.synced(), None);
    f.d.start().await;
    eventually("not acknowledged", || f.synced().is_some()).await;
    let (person, kept) = (f.peer("a", "b"), f.shared().unwrap());
    assert!(kept.active);
    assert_eq!(f.synced(), Some(person.sync_counter));
    assert_eq!(kept.counter, person.sync_counter);
    assert_eq!(hex::encode(kept.relation), person.relation);
    assert_eq!(*kept.token_to_peer, person.token);
    assert_eq!(*kept.token_from_peer, person.issued);
    assert!(kept.accepted);
    registered(&asker, true).await;
    // An object 0 may be a hold or an answer; a chunk with no kept hold is nothing.
    assert!(asker.sends(0).await, "the PC left an object 0");
    assert!(!asker.sends(1).await, "the PC fetched it");
    f.stop().await;
}

#[test]
fn a_pc_waits_for_its_devices_before_registering_shared_tokens() {
    let name = "a_pc_waits_for_its_devices_before_registering_shared_tokens";
    if std::env::var(CHILD).is_err() {
        let env = [
            (CHILD, "1"),
            ("HF_TEST_QUEUE_SECS", "1"),
            ("HF_TEST_GATE_SECS", "8"),
        ];
        return run_child(name, &env);
    }
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(waits_first());
}

async fn waits_first() {
    let f = fleet().await;
    let asker = f.asker();
    let started = Instant::now();
    f.start().await;
    eventually("not shared", || f.synced().is_some()).await;
    // Unless this machine was so slow that the wait is over.
    let early = asker.on().await;
    assert!(!early || started.elapsed() >= Duration::from_secs(7));
    registered(&asker, true).await;
    assert!(started.elapsed() >= Duration::from_secs(7));
    f.stop().await;
}

/// Who holds the token `a` gave `b`, asking whether `d` is on.
struct Asker {
    relay: RelaySender,
    mailbox: Id16,
    token: [u8; 16],
}

impl Asker {
    async fn on(&self) -> bool {
        let presence = self.relay.presence(&self.mailbox, &self.token).await;
        presence.unwrap().is_some()
    }

    /// Whether an object put into `d`'s mailbox is taken.
    async fn sends(&self, n: u64) -> bool {
        let body = Cursor::new(vec![0; 3]);
        let put = self
            .relay
            .send_object(&self.mailbox, &[7; 16], n, &self.token, 3, body);
        let taken = tokio::time::timeout(Duration::from_secs(5), put).await;
        matches!(taken, Ok(Ok(_)))
    }
}

async fn registered(asker: &Asker, wanted: bool) {
    let reached = async {
        while asker.on().await != wanted {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    };
    let reached = tokio::time::timeout(Duration::from_secs(40), reached).await;
    assert!(reached.is_ok(), "registered: not {wanted}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shared_relation_is_not_a_destination() {
    let f = fleet().await;
    f.start().await;
    eventually("not shared", || f.shared().is_some()).await;
    let names: Vec<_> = f.d.destinations().into_iter().map(|d| d.name).collect();
    assert_eq!(names, ["a"]);
    assert_eq!(f.state("d").devices.len(), 1);
    f.stop().await;
}

#[test]
fn an_unaccepted_person_is_shared_as_not_accepted_and_then_accepted() {
    let name = "an_unaccepted_person_is_shared_as_not_accepted_and_then_accepted";
    retried(name, unaccepted_then_accepted());
}

/// `b` invites `a`, so `a` has not accepted them until their first send gets a yes.
async fn unaccepted_then_accepted() {
    let mut t = strangers().await;
    let (d, d_steps) = device(&t.homes.path().join("d"), "d", &t.server.url).await;
    let start = PairStart::InvitePerson {
        by: InviteBy::Link,
        folder: None,
        name_hint: "b".into(),
    };
    std::mem::swap(&mut t.a, &mut t.b);
    std::mem::swap(&mut t.a_steps, &mut t.b_steps);
    let (id, link) = t.shown(start).await;
    let scanned = false;
    t.end(id, PairStart::JoinLink { link, scanned }, true).await;
    std::mem::swap(&mut t.a, &mut t.b);
    std::mem::swap(&mut t.a_steps, &mut t.b_steps);
    let mut f = Fleet { t, d, d_steps };
    pair_pc(&mut f).await;
    f.start().await;
    eventually("not shared", || f.synced().is_some()).await;
    assert!(f.shared().is_some_and(|s| s.active && !s.accepted));
    let file = f.t.homes.path().join("hello");
    std::fs::write(&file, "hello").unwrap();
    let to = f.t.b.destinations().remove(0).id;
    let files = vec![FileSource::Path(file)];
    f.t.b.send_files(&to, files).await.unwrap();
    let asked = loop {
        if let Event::FirstSend { id, .. } = f.t.a_steps.event().await {
            break id;
        }
    };
    f.t.a.accept_first(&asked, true).await.unwrap();
    eventually("not sent again", || f.shared().is_some_and(|s| s.accepted)).await;
    f.stop().await;
}

#[test]
fn a_pc_off_during_the_end_learns_it() {
    retried("a_pc_off_during_the_end_learns_it", off_during_the_end());
}

async fn off_during_the_end() {
    let f = fleet().await;
    f.start().await;
    eventually("not shared", || f.synced().is_some()).await;
    f.d.stop().await;
    f.remove_person().await;
    assert_eq!(f.state("a").ending.len(), 1);
    f.d.start().await;
    eventually("the end did not arrive", || {
        f.shared().is_some_and(|s| !s.active)
    })
    .await;
    let kept = f.shared().unwrap();
    assert!(kept.card.is_empty() && kept.token_to_peer.is_empty());
    assert!(kept.token_from_peer.is_empty() && kept.grant.is_none());
    eventually("the ending stays", || f.state("a").ending.is_empty()).await;
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_pc_gets_the_active_relations() {
    let mut t = strangers().await;
    let (d, d_steps) = device(&t.homes.path().join("d"), "d", &t.server.url).await;
    invite_person(&mut t).await;
    t.a.start().await;
    t.b.start().await;
    let mut f = Fleet { t, d, d_steps };
    pair_pc(&mut f).await;
    f.d.start().await;
    eventually("not shared", || f.shared().is_some_and(|s| s.active)).await;
    f.stop().await;
}

#[test]
fn removing_the_phone_drops_its_relations_and_hashes() {
    let name = "removing_the_phone_drops_its_relations_and_hashes";
    if std::env::var(CHILD).is_err() {
        return run_child(name, &[(CHILD, "1"), ("HF_TEST_GATE_SECS", "1")]);
    }
    tokio::runtime::Runtime::new().unwrap().block_on(removing());
}

async fn removing() {
    let f = fleet().await;
    f.start().await;
    eventually("not shared", || f.shared().is_some()).await;
    let asker = f.asker();
    registered(&asker, true).await;
    f.t.a.stop().await;
    let to = f.d.destinations().remove(0).id;
    f.d.remove_destination(&to).await.unwrap();
    assert!(f.state("d").shared.is_empty());
    registered(&asker, false).await;
    f.stop().await;
}

/// The PC takes the object and dies before it saves: no `ack`, so it goes again.
#[test]
fn a_pc_that_dies_before_saving_gets_it_again() {
    retried(
        "a_pc_that_dies_before_saving_gets_it_again",
        dies_before_saving(),
    );
}

async fn dies_before_saving() {
    let f = fleet().await;
    let (_, mut dying) = fake_receiver(&f.t.homes.path().join("d")).await;
    f.t.a.start().await;
    f.t.b.start().await;
    // The card goes to a PC too; three objects surely include the relation.
    for _ in 0..3 {
        let mut bytes = Vec::new();
        let next = dying.next(&mut bytes);
        let taken = tokio::time::timeout(Duration::from_secs(30), next).await;
        taken.expect("nothing was sent").unwrap();
    }
    dying.close().await;
    assert_eq!(f.synced(), None);
    assert!(f.shared().is_none());
    f.d.start().await;
    eventually("not sent again", || f.synced().is_some()).await;
    assert!(f.shared().is_some());
    f.stop().await;
}
