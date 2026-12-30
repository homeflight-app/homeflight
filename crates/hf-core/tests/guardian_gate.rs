//! A PC that is off, and its guardian. `a` sends, `b` guards, `c` is the target.
//! The three have no direct path: every object goes through the relay.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[allow(dead_code)]
#[path = "guardian_send/fake.rs"]
mod fake;

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use common::trio::{Trio, trio};
use common::{delivered, options, pipe_only, spools, until};
use fake::{b_is_offered, eventually, held_by_b, hold, home, in_child_with, record, send_bytes};
use hf_core::api::{Core, Direction};
use tempfile::TempDir;

/// `pipe_only` must also keep the three off the local network.
const NO_LAN: (&str, &str) = ("HF_TEST_NO_LAN", "1");
const SIZE: usize = 40 * 1024 * 1024;
/// The head and three chunks.
const OBJECTS: u64 = 4;

/// Bytes that no chunk out of place would give.
fn content() -> Vec<u8> {
    (0..SIZE)
        .map(|at| (at ^ (at >> 11)).to_le_bytes()[0])
        .collect()
}

/// The three with `c` off, and a file that `b` holds for it: the send's id.
async fn guarded() -> (Trio, String) {
    let t = trio().await;
    for core in [&t.a, &t.b, &t.c] {
        pipe_only(core, &t.server.url).await;
    }
    t.a.start().await;
    t.b.start().await;
    b_is_offered(&t.a).await;
    let id = send_bytes(&t, "file", content()).await;
    held_by_b(&t.a, &id).await;
    (t, id)
}

/// `c` has the file, once, from `a`.
fn has_it_once(c: &Core, homes: &Path) {
    let inbox = homes.join("c/inbox");
    let got = fs::read(inbox.join("file")).unwrap();
    assert!(got == content(), "other bytes");
    let files = fs::read_dir(inbox).unwrap().flatten();
    let files = files.filter(|f| f.path().is_file()).count();
    assert_eq!(files, 1);
    let listed = c.transfers();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].direction, Direction::Received);
    assert_eq!(listed[0].peer_name, "a");
}

async fn received(c: &Core) {
    eventually(|| c.transfers().iter().any(|t| delivered(&t.state))).await;
}

/// `a` starts again from its home, hears `c`'s `ack` and keeps nothing.
async fn sender_returns(homes: &TempDir, id: &str) {
    let home = homes.path().join("a");
    let a = Core::open(options(&home).0).unwrap();
    a.start().await;
    // The 30 s are for the delivery: on the Windows PC iroh alone took 5 s to bind before the relay opened.
    let connected = async {
        while !a.diagnostics().relay_connected {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let connected = tokio::time::timeout(Duration::from_secs(30), connected).await;
    assert!(connected.is_ok(), "never connected");
    let told = tokio::time::timeout(Duration::from_secs(30), until(&a, id, delivered));
    assert!(told.await.is_ok(), "not delivered within 30 s");
    // The spool is removed just after the record says `Delivered`.
    eventually(|| spools(&home) == 0).await;
    a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_file_arrives_with_the_sender_off() {
    if !in_child_with("the_file_arrives_with_the_sender_off", &[NO_LAN]) {
        return;
    }
    let (t, id) = guarded().await;
    let held = hold(&t, &id);
    let Trio {
        a,
        b,
        c,
        homes,
        server,
        ..
    } = t;
    a.stop().await;
    drop(a);
    c.start().await;
    received(&c).await;
    let emptied = async {
        while held.exists() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let emptied = tokio::time::timeout(Duration::from_secs(5), emptied).await;
    assert!(emptied.is_ok(), "the guardian still holds it");
    has_it_once(&c, homes.path());
    sender_returns(&homes, &id).await;
    has_it_once(&c, homes.path());
    b.stop().await;
    c.stop().await;
    drop(server);
}

/// How many objects of the hold in `dir` its guardian has pushed.
fn pushed(dir: &Path) -> u64 {
    record(dir)["delivered"].as_u64().unwrap_or(0)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_guardian_restart_does_not_duplicate_the_file() {
    if !in_child_with("a_guardian_restart_does_not_duplicate_the_file", &[NO_LAN]) {
        return;
    }
    let (t, id) = guarded().await;
    let held = hold(&t, &id);
    let guardian = home(&t, "b");
    let Trio {
        a,
        b,
        c,
        homes,
        server,
        ..
    } = t;
    a.stop().await;
    drop(a);
    c.start().await;
    let started = Instant::now();
    while pushed(&held) == 0 {
        assert!(started.elapsed() < Duration::from_mins(1), "nothing pushed");
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    b.stop().await;
    drop(b);
    assert!(pushed(&held) < OBJECTS, "stopped too late");
    assert!(
        !homes.path().join("c/inbox/file").exists(),
        "stopped too late"
    );
    let b = Core::open(options(&guardian).0).unwrap();
    b.start().await;
    received(&c).await;
    eventually(|| !held.exists()).await;
    has_it_once(&c, homes.path());
    sender_returns(&homes, &id).await;
    has_it_once(&c, homes.path());
    b.stop().await;
    c.stop().await;
    drop(server);
}
