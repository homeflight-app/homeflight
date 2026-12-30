//! The receiver refuses politely: `unsupported` for a control type it does not know (wire.md §7.3), and
//! `decline` for a transfer it has no space for.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::io::Cursor;
use std::time::Duration;

use common::{Relay, fake_receiver, paired_cores};
use hf_core::control::{self, Reply};
use hf_core::pipe::{self, Receiver};
use hf_core::state::{self, State};
use hf_crypto::envelope::{Seal, TagKey, seal_control};

/// The control map `{1: 99}`.
const TYPE_99: [u8; 4] = [0xa1, 0x01, 0x18, 0x63];

/// Sends object 0 of the envelope `envelope` from `b` to `a`, by the pipe.
async fn put(state: &State, receiver: &Receiver, envelope: [u8; 16], head: Vec<u8>) {
    let a = hf_core::peer::find(state, "a", state::now()).unwrap();
    let to = pipe::target(state, &a.prekey.identity, a.token).unwrap();
    let length = head.len() as u64;
    let outbox = receiver.outbox();
    // Refused until `a`, started just before, is connected.
    let taken = async {
        loop {
            let body = Cursor::new(head.clone());
            let put = outbox.send_object(&to.mailbox, &envelope, 0, &to.token, length, body);
            if put.await.is_ok() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let taken = tokio::time::timeout(Duration::from_secs(20), taken).await;
    assert!(taken.is_ok(), "`a` takes no object");
}

/// Sends `a` a control of type 99 from `b`, and returns the envelope's transfer id.
async fn send_unknown(state: &State, receiver: &Receiver) -> [u8; 16] {
    let now = state::now();
    let a = hf_core::peer::find(state, "a", now).unwrap();
    let key = state::identity_key(state).unwrap();
    let seal = Seal {
        key: &key,
        to: &a.prekey,
        tag_key: TagKey::Token(a.token),
        created: now,
        expires: now + 3600,
    };
    let sealed = seal_control(&seal, TYPE_99.to_vec()).unwrap();
    let envelope = sealed.manifest.unverified().transfer_id;
    put(state, receiver, envelope, sealed.head).await;
    envelope
}

/// The next answer `a` sends `b` within `wait`, past the card it greets `b` with.
async fn answer(state: &State, receiver: &mut Receiver, wait: Duration) -> Option<Reply> {
    let end = tokio::time::Instant::now() + wait;
    loop {
        let mut bytes = Vec::new();
        let next = tokio::time::timeout_at(end, receiver.next(&mut bytes)).await;
        next.ok()?.unwrap();
        let reply = control::open(state, &bytes, state::now()).unwrap().1;
        if !matches!(reply, Reply::Card(_)) {
            return Some(reply);
        }
    }
}

async fn started() -> (hf_core::api::Core, Relay, State, Receiver) {
    let (a, _b, relay) = paired_cores().await;
    let (state, receiver) = fake_receiver(&relay.homes.path().join("b")).await;
    a.start().await;
    (a, relay, state, receiver)
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unknown_control_type_is_answered_unsupported() {
    let (a, _relay, state, mut b) = started().await;
    let envelope = send_unknown(&state, &b).await;
    let reply = answer(&state, &mut b, Duration::from_secs(20)).await;
    let wanted = Reply::Unsupported {
        transfer: envelope,
        what: 99,
    };
    assert_eq!(reply, Some(wanted));
    a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn unsupported_is_never_answered() {
    let (a, _relay, state, mut b) = started().await;
    let to = hf_core::peer::find(&state, "a", state::now()).unwrap();
    let reply = Reply::Unsupported {
        transfer: [5; 16],
        what: 99,
    };
    let (envelope, head) = control::seal(&state, &to, &reply, state::now()).unwrap();
    put(&state, &b, envelope, head).await;
    // The one answer is to the unknown type that follows it.
    let unknown = send_unknown(&state, &b).await;
    let first = answer(&state, &mut b, Duration::from_secs(20)).await;
    assert!(
        matches!(first, Some(Reply::Unsupported { transfer, .. }) if transfer == unknown),
        "{first:?}"
    );
    assert_eq!(answer(&state, &mut b, Duration::from_secs(3)).await, None);
    a.stop().await;
}

#[cfg(target_os = "linux")] // procfs has no free blocks: an inbox symlinked to it reports no space.
#[tokio::test(flavor = "multi_thread")]
async fn the_sender_shows_no_space() {
    use std::os::unix::fs::symlink;

    use common::{no_spools, send, until};
    use hf_delivery::{FailReason, SendState};

    let (a, b, relay) = paired_cores().await;
    // An inbox on a file system with no free block.
    let inbox = relay.homes.path().join("b/inbox");
    let _ = std::fs::remove_dir(&inbox);
    symlink("/proc/self", &inbox).unwrap();
    a.start().await;
    b.start().await;
    let (id, _) = send(&relay, &a, "note.bin").await;
    let no_space = |s: &SendState| matches!(s, SendState::Failed(FailReason::NoSpace, _));
    until(&a, &id, no_space).await;
    no_spools(&relay.homes.path().join("a")).await;
    a.stop().await;
    b.stop().await;
}
