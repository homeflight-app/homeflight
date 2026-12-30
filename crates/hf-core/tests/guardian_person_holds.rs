//! A PC holds for a person its owner's phone shared (wire §5.2 rule 1(b)): `a` is the PC, `b` plays
//! the person, `c` the phone, which is the target.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::path::PathBuf;
use std::time::Duration;

use common::people::store;
use common::trio::{Trio, trio};
use common::{CHILD, fake_receiver, run_child};
use hf_core::control::{self, Reply};
use hf_core::peer;
use hf_core::pipe::{self, Receiver};
use hf_core::state::{self, Device, PairKind, Secret, SharedRelation, State, Store};
use hf_crypto::envelope::seal_hold;
use hf_crypto::keys::Signer;
use hf_proto::common::{Ext, Id16};
use hf_proto::envelope::header::{EnvelopeHeader, Head};
use hf_proto::holder::{HoldHead, HoldInstructions};
use hf_proto::identity::card::SignedCard;

/// The token the phone gave the person, and the one the person gave the phone.
const FROM_PERSON: [u8; 16] = [0x11; 16];
const TO_PERSON: [u8; 16] = [0x22; 16];

const CHUNK: &[u8] = &[7; 1000];

/// The gate is open at once and the queue looks each second.
fn in_child(name: &str) -> bool {
    let child = std::env::var_os(CHILD).is_some();
    if !child {
        let envs = [
            (CHILD, "1"),
            ("HF_TEST_QUEUE_SECS", "1"),
            ("HF_TEST_GATE_SECS", "0"),
            ("HF_TEST_NO_LAN", "1"),
        ];
        run_child(name, &envs);
    }
    child
}

fn take_out(state: &mut State, name: &str) -> Device {
    let at = state.devices.iter().position(|d| d.name == name).unwrap();
    state.devices.remove(at)
}

fn card(hex_card: &str) -> SignedCard {
    SignedCard::decode(&hex::decode(hex_card).unwrap()).unwrap()
}

/// `b` is no device of `a` but a person `c` shared with it.
fn make_a_person(t: &Trio) {
    let a_home = store(&t.homes.path().join("a"));
    let mut a = a_home.load().unwrap();
    let person = take_out(&mut a, "b");
    let phone = a.devices.iter().find(|d| d.name == "c").unwrap();
    a.shared.push(SharedRelation {
        from: phone.identity.clone(),
        relation: [9; 16],
        card: Secret::from(person.card),
        token_to_peer: Secret::from(hex::encode(TO_PERSON)),
        token_from_peer: Secret::from(hex::encode(FROM_PERSON)),
        grant: None,
        active: true,
        counter: 1,
        accepted: true,
        heard: state::now(),
    });
    a_home.save(&a).unwrap();

    let b_home = store(&t.homes.path().join("b"));
    let mut b = b_home.load().unwrap();
    let pc = take_out(&mut b, "a");
    let listed = hf_proto::control::Guardians {
        cards: vec![card(&pc.card)],
        issued: 1,
        ..hf_proto::control::Guardians::default()
    };
    let phone = b.devices.iter_mut().find(|d| d.name == "c").unwrap();
    phone.kind = PairKind::Person;
    phone.token = hex::encode(FROM_PERSON);
    phone.issued = hex::encode(TO_PERSON);
    phone.guardians = Secret::from(hex::encode(listed.encode()));
    b_home.save(&b).unwrap();
}

/// A device that puts raw objects in `a`'s mailbox and reads what comes back.
struct Raw {
    state: State,
    inbox: Receiver,
    a: SignedCard,
    token: [u8; 16],
}

impl Raw {
    async fn new(t: &Trio, name: &str, a: SignedCard, token: [u8; 16]) -> Self {
        let (state, inbox) = fake_receiver(&t.homes.path().join(name)).await;
        Raw {
            state,
            inbox,
            a,
            token,
        }
    }

    /// Whether `a` took the object within `tries`.
    async fn put(&self, tid: Id16, n: u64, bytes: &[u8], tries: u32) -> bool {
        let identity = self.a.unverified().identity;
        let to = pipe::target(&self.state, &identity, self.token).unwrap();
        for _ in 0..tries {
            let body = std::io::Cursor::new(bytes.to_vec());
            let length = bytes.len() as u64;
            let outbox = self.inbox.outbox();
            let put = outbox.send_object(&to.mailbox, &tid, n, &to.token, length, body);
            let put = tokio::time::timeout(Duration::from_secs(5), put).await;
            if matches!(put, Ok(Ok(_))) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        false
    }

    /// Object 0 of a hold of `chunks` chunks and `total` bytes for `c`.
    fn hold(&self, t: &Trio, tid: Id16, chunks: u32, total: u64) -> Vec<u8> {
        let key = state::identity_key(&self.state).unwrap();
        let a = store(&t.homes.path().join("a")).load().unwrap();
        let phone = a.devices.iter().find(|d| d.name == "c").unwrap();
        let head = Head {
            header: EnvelopeHeader {
                transfer_id: tid,
                padded_size: u64::from(chunks) << 24,
                chunk_count: chunks.into(),
                ..EnvelopeHeader::default()
            },
            manifest: vec![1; 100],
            ext: Ext::default(),
        };
        let instructions = HoldInstructions {
            transfer_id: tid,
            sender: key.public(),
            target: card(&phone.card),
            send_token: FROM_PERSON,
            hold_until: state::now() + 24 * 3600,
            objects: u64::from(chunks) + 1,
            total_bytes: total,
            holder: hf_crypto::ids::device_id(&self.a.unverified().identity),
            ..HoldInstructions::default()
        };
        let sealed = seal_hold(&instructions, &key, &self.a.unverified().prekey).unwrap();
        HoldHead {
            instructions: sealed,
            head,
            ext: Ext::default(),
        }
        .encode()
    }
}

/// A started `a`, and the person with it.
async fn person() -> (Trio, Raw) {
    let t = trio().await;
    make_a_person(&t);
    let a = store(&t.homes.path().join("a")).load().unwrap();
    let a = card(a.card.as_deref().unwrap());
    t.a.start().await;
    let b = Raw::new(&t, "b", a, FROM_PERSON).await;
    (t, b)
}

fn held(t: &Trio, tid: Id16) -> PathBuf {
    t.homes.path().join("a/held").join(hex::encode(tid))
}

async fn until(what: &str, done: impl Fn() -> bool) {
    let reached = async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let reached = tokio::time::timeout(Duration::from_secs(30), reached).await;
    assert!(reached.is_ok(), "{what}");
}

/// Object 0 and both chunks of a hold of `tid`, stored by `a`.
async fn hold_whole(t: &Trio, b: &Raw, tid: Id16) {
    let zero = b.hold(t, tid, 2, 10_000);
    assert!(b.put(tid, 0, &zero, 50).await, "object 0 not taken");
    assert!(b.put(tid, 1, CHUNK, 5).await, "chunk 1 not taken");
    assert!(b.put(tid, 2, CHUNK, 5).await, "chunk 2 not taken");
    let record = held(t, tid).join("record.json");
    until("not stored", || {
        std::fs::read_to_string(&record).is_ok_and(|r| r.contains("[2,1000,"))
    })
    .await;
    assert!(held(t, tid).join("person").exists());
}

/// What `c`, the phone, says when it ends the relation.
async fn end(t: &Trio) {
    let a = store(&t.homes.path().join("a")).load().unwrap();
    let mut shared = a.shared[0].clone();
    let a = card(a.card.as_deref().unwrap());
    shared.active = false;
    shared.counter = state::now();
    let c = store(&t.homes.path().join("c")).load().unwrap();
    let to = peer::find(&c, "a", state::now()).unwrap();
    let reply = Reply::RelationSync {
        shared: Box::new(shared),
        envelope: [0; 16],
        hash: [0; 32],
    };
    let (envelope, head) = control::seal(&c, &to, &reply, state::now()).unwrap();
    let c = Raw::new(t, "c", a, to.token).await;
    assert!(c.put(envelope, 0, &head, 50).await, "the end not taken");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chunk_without_a_kept_hold_is_not_fetched() {
    if !in_child("a_chunk_without_a_kept_hold_is_not_fetched") {
        return;
    }
    let (t, b) = person().await;
    hold_whole(&t, &b, [1; 16]).await;
    assert!(!b.put([2; 16], 1, CHUNK, 1).await, "fetched");
    assert!(!held(&t, [2; 16]).exists());
    t.a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_person_hold_reaches_the_sender_as_decline() {
    if !in_child("a_refused_person_hold_reaches_the_sender_as_decline") {
        return;
    }
    let (t, mut b) = person().await;
    // More than one person may send over the relay in a day.
    let zero = b.hold(&t, [1; 16], 20, 200 * 1024 * 1024);
    assert!(b.put([1; 16], 0, &zero, 50).await);
    let mut bytes = Vec::new();
    let next = b.inbox.next(&mut bytes);
    tokio::time::timeout(Duration::from_secs(30), next)
        .await
        .expect("an answer")
        .unwrap();
    let answer = control::open(&b.state, &bytes, state::now()).unwrap().1;
    let declined = Reply::Decline {
        transfer: [1; 16],
        reason: 3,
    };
    assert_eq!(answer, declined);
    assert!(!held(&t, [1; 16]).exists());
    t.a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_end_deletes_the_hold_and_refuses_the_next() {
    if !in_child("an_end_deletes_the_hold_and_refuses_the_next") {
        return;
    }
    let (t, b) = person().await;
    hold_whole(&t, &b, [1; 16]).await;
    Box::pin(end(&t)).await;
    until("the hold stays", || !held(&t, [1; 16]).exists()).await;
    // The same round, opened while the relation lived.
    let zero = b.hold(&t, [2; 16], 2, 10_000);
    b.put([2; 16], 0, &zero, 1).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!held(&t, [2; 16]).exists());
    t.a.stop().await;
}
