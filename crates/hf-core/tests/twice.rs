//! On a slow line every byte of a file leaves its sender once.
#![cfg(feature = "iroh")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[allow(dead_code)]
#[path = "../../hf-transport-relay/tests/slow/proxy.rs"]
mod proxy;

use std::fs;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

use common::{CHILD, Relay, Restartable, delivered, paired_cores_on, pipe_only, run_child, until};
use hf_core::api::{Core, FileSource};
use hf_delivery::SendState;
use proxy::{Speed, front, slow_proxy};

const MB: usize = 1024 * 1024;

fn in_child(name: &str) -> bool {
    let child = std::env::var_os(CHILD).is_some();
    if !child {
        run_child(name, &[(CHILD, "1"), ("HF_TEST_NO_LAN", "1")]);
    }
    child
}

async fn homes(speed_up: u64) -> (Core, Core, Relay, Speed) {
    let (socket, addr) = front();
    let server = Restartable::start_behind(format!("http://{addr}"));
    let speed = slow_proxy(socket, server.addr);
    let (a, b, relay) = paired_cores_on(server).await;
    for core in [&a, &b] {
        pipe_only(core, &relay.server.url).await;
        core.start().await;
    }
    while relay.server.live_connections() < 2 {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    speed.up.store(speed_up, Relaxed);
    speed.sent.store(0, Relaxed);
    speed.puts.lock().unwrap().clear();
    (a, b, relay, speed)
}

async fn send(a: &Core, relay: &Relay, size: usize) -> String {
    let path = relay.homes.path().join("big");
    fs::write(&path, vec![7u8; size]).unwrap();
    let id = a.send_files("b", vec![FileSource::Path(path)]).await;
    id.unwrap()
}

/// Waits for the delivery and checks what left, against the file; a failure lists each `PUT` of the pipe.
async fn report(what: &str, a: &Core, id: &str, speed: &Speed, size: usize) {
    until(a, id, delivered).await;
    tokio::time::sleep(Duration::from_secs(8)).await;
    let puts = speed.puts.lock().unwrap().clone();
    let puts: Vec<String> = puts
        .iter()
        .map(|p| p.rsplit('/').take(2).collect::<Vec<_>>())
        .map(|p| format!("{}/{}", &p[1][..6.min(p[1].len())], p[0]))
        .collect();
    let sent = speed.sent.load(Relaxed);
    #[allow(clippy::cast_precision_loss)]
    let times = sent as f64 / size as f64;
    assert!(
        sent < size as u64 * 5 / 4,
        "{what}: {sent} bytes for {size} ({times:.2}x), puts {puts:?}"
    );
}

async fn normal(what: &str, size: usize, rate: usize) {
    let (a, b, relay, speed) = homes(rate as u64).await;
    let id = send(&a, &relay, size).await;
    report(what, &a, &id, &speed, size).await;
    a.stop().await;
    b.stop().await;
}

/// The sender stops in the middle of the chunk and starts again; with `receiver`, the receiver too.
async fn again(what: &str, receiver: bool) {
    let size = 8 * MB;
    let (a, b, relay, speed) = homes(MB as u64).await;
    let id = send(&a, &relay, size).await;
    until(&a, &id, |s| matches!(s, SendState::Sending(60..=80))).await;
    a.stop().await;
    // What was left of the cut upload drains.
    tokio::time::sleep(Duration::from_secs(3)).await;
    speed.sent.store(0, Relaxed);
    speed.puts.lock().unwrap().clear();
    if receiver {
        b.stop().await;
        b.start().await;
    }
    a.start().await;
    report(what, &a, &id, &speed, size).await;
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn one_chunk_leaves_once() {
    if in_child("one_chunk_leaves_once") {
        normal("one chunk", 8 * MB, 2 * MB).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn two_chunks_leave_once() {
    if in_child("two_chunks_leave_once") {
        normal("two chunks", 20 * MB, 4 * MB).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sender_that_starts_again() {
    if in_child("a_sender_that_starts_again") {
        again("sender again", false).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sender_that_starts_again_to_a_receiver_that_did_too() {
    if in_child("a_sender_that_starts_again_to_a_receiver_that_did_too") {
        again("both again", true).await;
    }
}
