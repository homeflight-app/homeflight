//! What the target signed reaches who was off: the guardian through the sender, and the sender through the
//! guardian (wire.md §5.2 rules 5 and 10).

use std::time::Duration;

use hf_core::api::Core;
use hf_core::control::{self, Reply};
use hf_core::state::{self, PairKind, Store};
use hf_crypto::ids::device_id;
use hf_crypto::kdf::hash;
use hf_crypto::keys::{IdentityKey, Signer};
use hf_delivery::SendState;
use hf_proto::common::{Ext, Hash32, Id16, PublicKey};
use hf_proto::control::Ack;
use hf_proto::envelope::manifest::{KIND_CONTROL, Manifest};

use super::common::people::take_for_running;
use super::common::trio::{Trio, trio};
use super::common::{WAITING, delivered, no_spools, options, state_of, until};
use super::fake::{
    Fake, arrived, b_is_offered, eventually, held_by_b, hold, home, identity, in_child,
    in_child_with, record, send, store, tid,
};

/// The guardian was off when its target got the send: it is told when it is back.
#[tokio::test(flavor = "multi_thread")]
async fn a_guardian_that_was_off_is_told_of_the_delivery() {
    // In one process, a device that starts again soon does not greet again.
    let name = "receipt::a_guardian_that_was_off_is_told_of_the_delivery";
    if !in_child_with(name, &[("HF_TEST_GREET_SECS", "1")]) {
        return;
    }
    let mut t = trio().await;
    t.a.start().await;
    t.b.start().await;
    b_is_offered(&t.a).await;
    let id = send(&t, "file", 9).await;
    held_by_b(&t.a, &id).await;
    t.b.stop().await;
    t.c.start().await;
    until(&t.a, &id, delivered).await;
    // Its own `ack` to the guardian is given up.
    t.c.stop().await;
    tokio::time::sleep(Duration::from_secs(40)).await;
    assert!(hold(&t, &id).exists());
    // Nor does a restart make this device forget it.
    t.a.stop().await;
    t = restarted(t);
    t.a.start().await;
    t.b.start().await;
    eventually(|| !hold(&t, &id).exists()).await;
    t.a.stop().await;
    t.b.stop().await;
}

/// The guardian delivers while the sender is off, and the target is off when the sender is back.
#[tokio::test(flavor = "multi_thread")]
async fn a_send_delivered_while_the_sender_was_off_is_known_to_be() {
    let name = "receipt::a_send_delivered_while_the_sender_was_off_is_known_to_be";
    if !in_child_with(name, &[("HF_TEST_GREET_SECS", "1")]) {
        return;
    }
    let mut t = trio().await;
    t.a.start().await;
    t.b.start().await;
    b_is_offered(&t.a).await;
    let id = send(&t, "file", 9).await;
    held_by_b(&t.a, &id).await;
    t.a.stop().await;
    t.c.start().await;
    // The target's `ack` reached the guardian.
    eventually(|| arrived(t.homes.path(), "file", 9) && !hold(&t, &id).exists()).await;
    // And the one to the sender is given up.
    tokio::time::sleep(Duration::from_secs(40)).await;
    t.c.stop().await;
    // Nor does a restart make the guardian forget it.
    t.b.stop().await;
    t = restarted(t);
    t.b.start().await;
    t.a.start().await;
    until(&t.a, &id, delivered).await;
    no_spools(&home(&t, "a")).await;
    // `a` says that it knows.
    eventually(|| !owes(&t, &id)).await;
    t.a.stop().await;
    t.b.stop().await;
}

/// Whether the guardian `b` keeps a receipt of the send `id` on disk.
fn owes(t: &Trio, id: &str) -> bool {
    let list = std::fs::read(home(t, "b").join("owed.json")).unwrap_or_default();
    let list: Vec<serde_json::Value> = serde_json::from_slice(&list).unwrap_or_default();
    let id = serde_json::json!(tid(id));
    list.iter().any(|o| o["transfer"] == id)
}

/// `b` has what `c` signed for `a`, which is off.
async fn owed() -> (Trio, String) {
    let t = trio().await;
    t.a.start().await;
    t.b.start().await;
    b_is_offered(&t.a).await;
    let id = send(&t, "file", 9).await;
    held_by_b(&t.a, &id).await;
    t.a.stop().await;
    t.c.start().await;
    eventually(|| owes(&t, &id)).await;
    (t, id)
}

/// A sender that got it and did nothing with it gets it again.
#[tokio::test(flavor = "multi_thread")]
async fn a_receipt_that_is_not_confirmed_goes_again() {
    let name = "receipt::a_receipt_that_is_not_confirmed_goes_again";
    if !in_child_with(name, &[("HF_TEST_OWED_SECS", "1")]) {
        return;
    }
    let (t, id) = owed().await;
    // The target's own is given up.
    tokio::time::sleep(Duration::from_secs(40)).await;
    t.c.stop().await;
    let mut a = Fake::new(&t, "a").await;
    // It is there: `b` hears it.
    let other = Reply::Cancel { transfer: [8; 16] };
    a.control("b", &other).await;
    let other = Reply::Ack {
        transfer: [8; 16],
        manifest_hash: [8; 32],
    };
    a.control("b", &other).await;
    for _ in 0..2 {
        loop {
            let (_, _, bytes) = a.next().await;
            let told = control::open(&a.state, &bytes, state::now());
            if told.is_ok_and(
                |(_, r)| matches!(r, Reply::Ack { transfer, .. } if transfer == tid(&id)),
            ) {
                break;
            }
        }
    }
    assert!(owes(&t, &id));
    a.inbox.close().await;
    t.a.start().await;
    until(&t.a, &id, delivered).await;
    eventually(|| !owes(&t, &id)).await;
    t.a.stop().await;
    t.b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_the_sender_or_the_target_forgets_the_receipt() {
    if !in_child("receipt::removing_the_sender_or_the_target_forgets_the_receipt") {
        return;
    }
    for name in ["a", "c"] {
        let (mut t, id) = owed().await;
        t.c.stop().await;
        if name == "c" {
            // Also before the service starts.
            t.b.stop().await;
            t = restarted(t);
        }
        let mut all = t.b.destinations().into_iter();
        let gone = all.find(|d| d.name == name).unwrap().id;
        t.b.remove_destination(&gone).await.unwrap();
        assert!(!owes(&t, &id), "`{name}` is gone");
        t.b.stop().await;
    }
}

/// `t` with `a` and `b`, both stopped, as after its process ended.
pub fn restarted(t: Trio) -> Trio {
    let (a_home, b_home) = (home(&t, "a"), home(&t, "b"));
    let Trio {
        a,
        b,
        c,
        homes,
        server,
        ..
    } = t;
    drop((a, b));
    let (a, a_steps) = options(&a_home);
    let (a, b) = (Core::open(a), Core::open(options(&b_home).0));
    Trio {
        a: a.unwrap(),
        b: b.unwrap(),
        c,
        homes,
        a_steps,
        server,
    }
}

/// What `by` signs to `guardian` when it acknowledges `transfer`.
fn signed(
    by: &IdentityKey,
    guardian: &PublicKey,
    transfer: Id16,
    manifest_hash: Hash32,
) -> Vec<u8> {
    let now = state::now();
    let ack = Ack {
        transfer,
        manifest_hash,
        received: now,
        receipt: None,
        ext: Ext::default(),
    };
    signed_control(by, guardian, ack.encode())
}

/// [`signed`], over what a receipt may measure.
fn long(by: &IdentityKey, guardian: &PublicKey, transfer: Id16, manifest_hash: Hash32) -> Vec<u8> {
    let ack = Ack {
        transfer,
        manifest_hash,
        received: 1,
        receipt: Some(vec![0; 1024]),
        ext: Ext::default(),
    };
    signed_control(by, guardian, ack.encode())
}

fn signed_control(by: &IdentityKey, guardian: &PublicKey, control: Vec<u8>) -> Vec<u8> {
    let now = state::now();
    let manifest = Manifest {
        transfer_id: [9; 16],
        kind: KIND_CONTROL,
        sender: by.public(),
        recipient: device_id(guardian),
        created: now,
        expires: now + 60,
        prekey_created: now,
        control: Some(control),
        ..Manifest::default()
    };
    by.sign(manifest).encode()
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_receipt_of_the_target_for_this_send_delivers_it() {
    if !in_child("receipt::only_a_receipt_of_the_target_for_this_send_delivers_it") {
        return;
    }
    let t = trio().await;
    let mut b = Fake::new(&t, "b").await;
    t.a.start().await;
    b_is_offered(&t.a).await;
    let id = send(&t, "file", 9).await;
    let hold = b.hold().await;
    b.chunk(&id, 1).await;
    let sent = record(&home(&t, "a").join("outgoing").join(&id));
    let sent = hex::decode(sent["manifest_hash"].as_str().unwrap()).unwrap();
    let sent: Hash32 = sent.try_into().unwrap();
    let kept = hash(&hold.head.encode());
    let key = |name: &str| state::identity_key(&store(&t, name).load().unwrap()).unwrap();
    let (c, me, a) = (key("c"), identity(&b.state), key("a").public());
    let good = signed(&c, &me, tid(&id), sent);
    let bad = [
        vec![],
        vec![0xff; 300],
        good[..good.len() - 1].to_vec(),
        signed(&key("b"), &me, tid(&id), sent),
        signed(&c, &a, tid(&id), sent),
        signed(&c, &me, [8; 16], sent),
        // Of an earlier manifest of this send, or of what the guardian keeps.
        signed(&c, &me, tid(&id), [8; 32]),
        signed(&c, &me, tid(&id), kept),
        long(&c, &me, tid(&id), sent),
    ];
    let bring = |manifest_hash, signed: &Vec<u8>| Reply::Receipt {
        transfer: tid(&id),
        manifest_hash,
        signed: signed.clone(),
    };
    // The rest of the `ack` is read all the same: `b` keeps the send.
    b.control("a", &bring(kept, &bad[1])).await;
    held_by_b(&t.a, &id).await;
    for (at, bad) in bad.iter().enumerate() {
        for hash in [sent, kept] {
            b.control("a", &bring(hash, bad)).await;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(state_of(&t.a, &id), SendState::HeldBy("b".into()), "{at}");
    }
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(
        state_of(&t.a, &id),
        SendState::HeldBy("b".into()),
        "the last"
    );
    b.control("a", &bring(sent, &good)).await;
    until(&t.a, &id, delivered).await;
    let first = state_of(&t.a, &id);
    no_spools(&home(&t, "a")).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    b.control("a", &bring(sent, &good)).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(state_of(&t.a, &id), first, "again");
    t.a.stop().await;
}

/// A good receipt, brought by a person who is no guardian of the target.
#[tokio::test(flavor = "multi_thread")]
async fn only_a_guardian_of_the_target_brings_a_receipt() {
    if !in_child("receipt::only_a_guardian_of_the_target_brings_a_receipt") {
        return;
    }
    let t = trio().await;
    let b = Fake::new(&t, "b").await;
    t.a.start().await;
    take_for_running(&t.a, "b", PairKind::Person).await;
    let id = send(&t, "file", 9).await;
    let dir = home(&t, "a").join("outgoing").join(&id);
    let sealed = || record(&dir)["manifest_hash"].as_str().map(str::to_owned);
    until(&t.a, &id, |s| *s == WAITING).await;
    let sent: Hash32 = hex::decode(sealed().unwrap()).unwrap().try_into().unwrap();
    let c = state::identity_key(&store(&t, "c").load().unwrap()).unwrap();
    let bring = Reply::Receipt {
        transfer: tid(&id),
        manifest_hash: sent,
        signed: signed(&c, &identity(&b.state), tid(&id), sent),
    };
    b.control("a", &bring).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(state_of(&t.a, &id), WAITING);
    // By a guardian it counts.
    take_for_running(&t.a, "b", PairKind::Own).await;
    b.control("a", &bring).await;
    until(&t.a, &id, delivered).await;
    t.a.stop().await;
}
