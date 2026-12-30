//! The receiver's `ack` is lost after every object arrived, with only the relay between the two: a
//! later try asks for it again, for a send and for a hold.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[allow(dead_code)]
#[path = "guardian_send/fake.rs"]
mod fake;

use std::fs;
use std::path::Path;
use std::time::Duration;

use common::trio::{Trio, trio};
use common::{
    CHILD, Relay, delivered, fake_receiver, paired_cores, pipe_only, run_child, send, until,
};
use fake::{Fake, b_is_offered, eventually, held_by_b, hold, record, tid};
use hf_core::api::{Core, Direction};
use hf_core::control::{self, Reply};
use hf_core::state;
use hf_delivery::{SendState, WaitReason};
use hf_proto::common::Id16;

/// The head and one chunk.
const OBJECTS: usize = 2;

/// Whether this is the process that runs the test `name`: the timers are set for a whole one.
fn in_child(name: &str) -> bool {
    let child = std::env::var_os(CHILD).is_some();
    if !child {
        let envs = [
            (CHILD, "1"),
            ("HF_TEST_QUEUE_SECS", "1"),
            ("HF_TEST_STALL_SECS", "15"),
            // `pipe_only` must also keep the homes off the local network.
            ("HF_TEST_NO_LAN", "1"),
        ];
        run_child(name, &envs);
    }
    child
}

async fn fake(home: &Path) -> Fake {
    let (state, inbox) = fake_receiver(home).await;
    Fake { state, inbox }
}

/// Takes the head and the chunk of `transfer`, and says nothing.
async fn taken(receiver: &mut Fake, transfer: Id16) -> Vec<Vec<u8>> {
    let mut got = Vec::new();
    while got.len() < OBJECTS {
        let (tid, n, bytes) = receiver.next().await;
        if tid == transfer {
            assert_eq!(n, got.len() as u64);
            got.push(bytes);
        }
    }
    got
}

/// From the mailbox of `home`, whose device is stopped, puts `objects` in the mailbox of `to` and takes
/// the `ack` that comes back: it is lost there.
async fn put_and_lose_the_ack(home: &Path, to: &str, transfer: Id16, objects: &[Vec<u8>]) {
    let mut mailbox = fake(home).await;
    for (n, bytes) in (0..).zip(objects) {
        mailbox.put(to, transfer, n, bytes).await;
    }
    loop {
        let (_, _, bytes) = mailbox.next().await;
        if let Ok((_, Reply::Ack { transfer: of, .. })) =
            control::open(&mailbox.state, &bytes, state::now())
            && of == transfer
        {
            break;
        }
    }
    mailbox.inbox.close().await;
}

/// The file is in `inbox` once.
fn is_there_once(inbox: &Path) {
    let files = fs::read_dir(inbox).unwrap().flatten();
    assert_eq!(files.filter(|f| f.path().is_file()).count(), 1);
}

/// `receiver` has the file `name`, once, and lists it once.
fn has_it_once(receiver: &Core, inbox: &Path) {
    is_there_once(inbox);
    let listed = receiver.transfers();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].direction, Direction::Received);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_whose_ack_was_lost_ends_delivered() {
    if in_child("a_send_whose_ack_was_lost_ends_delivered") {
        lost_ack(false).await;
    }
}

/// What tells a repeated transfer is not in the list the user sees.
#[tokio::test(flavor = "multi_thread")]
async fn a_repeated_transfer_after_clearing_is_answered_and_not_stored_again() {
    if in_child("a_repeated_transfer_after_clearing_is_answered_and_not_stored_again") {
        lost_ack(true).await;
    }
}

/// `b` has the file and its `ack` is lost; with `clears`, it clears its list before `a` asks again.
async fn lost_ack(clears: bool) {
    let (a, b, relay) = paired_cores().await;
    pipe_only(&a, &relay.server.url).await;
    pipe_only(&b, &relay.server.url).await;
    let inbox = relay.homes.path().join("b/inbox");
    let (id, objects) = sent_to_nobody(&a, &relay).await;

    b.start().await;
    put_and_lose_the_ack(&relay.homes.path().join("a"), "b", tid(&id), &objects).await;
    has_it_once(&b, &inbox);
    if clears {
        clear_and_repeat(&b, &relay, tid(&id), &objects).await;
    }

    a.start().await;
    until(&a, &id, delivered).await;
    is_there_once(&inbox);
    assert_eq!(b.transfers().len(), usize::from(!clears));
    a.stop().await;
    b.stop().await;
}

/// A send of `a` whose objects all went and nobody confirmed; `a` is stopped.
async fn sent_to_nobody(a: &Core, relay: &Relay) -> (String, Vec<Vec<u8>>) {
    let mut silent = fake(&relay.homes.path().join("b")).await;
    a.start().await;
    let (id, _) = send(relay, a, "file").await;
    let objects = taken(&mut silent, tid(&id)).await;
    let unconfirmed = SendState::Waiting(WaitReason::Confirmation);
    until(a, &id, |s| *s == unconfirmed).await;
    a.stop().await;
    silent.inbox.close().await;
    (id, objects)
}

/// `b` clears its list, and every object comes once more: what `a` does by itself is ask with the head.
async fn clear_and_repeat(b: &Core, relay: &Relay, transfer: Id16, objects: &[Vec<u8>]) {
    b.clear_history().await.unwrap();
    // An `ack` is not repeated within 2 s.
    tokio::time::sleep(Duration::from_secs(3)).await;
    put_and_lose_the_ack(&relay.homes.path().join("a"), "b", transfer, objects).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hold_whose_ack_was_lost_is_deleted() {
    if !in_child("a_hold_whose_ack_was_lost_is_deleted") {
        return;
    }
    let t = trio().await;
    for core in [&t.a, &t.b, &t.c] {
        pipe_only(core, &t.server.url).await;
    }
    t.a.start().await;
    t.b.start().await;
    b_is_offered(&t.a).await;
    let id = fake::send(&t, "file", 9).await;
    held_by_b(&t.a, &id).await;
    t.a.stop().await;
    let held = hold(&t, &id);
    let Trio { b, c, homes, .. } = &t;

    let mut silent = fake(&homes.path().join("c")).await;
    let objects = taken(&mut silent, tid(&id)).await;
    eventually(|| record(&held)["delivered"] == OBJECTS).await;
    b.stop().await;
    silent.inbox.close().await;

    c.start().await;
    put_and_lose_the_ack(&homes.path().join("b"), "c", tid(&id), &objects).await;
    has_it_once(c, &homes.path().join("c/inbox"));
    assert!(held.exists());

    b.start().await;
    let emptied = async {
        while held.exists() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let emptied = tokio::time::timeout(Duration::from_mins(1), emptied).await;
    assert!(emptied.is_ok(), "the guardian still holds it");
    has_it_once(c, &homes.path().join("c/inbox"));
    b.stop().await;
    c.stop().await;
}

/// The sender goes on, and asks for the `ack` within seconds.
#[tokio::test(flavor = "multi_thread")]
async fn a_running_sender_asks_again_for_a_lost_ack() {
    if !in_child("a_running_sender_asks_again_for_a_lost_ack") {
        return;
    }
    let (a, b, relay) = paired_cores().await;
    pipe_only(&a, &relay.server.url).await;
    pipe_only(&b, &relay.server.url).await;
    let home_b = relay.homes.path().join("b");
    let mut silent = fake(&home_b).await;
    a.start().await;
    let (id, _) = send(&relay, &a, "file").await;
    taken(&mut silent, tid(&id)).await;
    let asked = async {
        loop {
            let (of, n, _) = silent.next().await;
            if of == tid(&id) {
                return n;
            }
        }
    };
    let asked = tokio::time::timeout(Duration::from_secs(8), asked).await;
    assert_eq!(asked.expect("asked within 8 s"), 0, "the head alone");
    silent.inbox.close().await;
    // One that has nothing of it gets it all, once.
    b.start().await;
    until(&a, &id, delivered).await;
    has_it_once(&b, &home_b.join("inbox"));
    a.stop().await;
    b.stop().await;
}
