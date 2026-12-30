//! On a path where one chunk takes longer than the queue's limit a file arrives at the first try, and
//! nobody is told that the other device is off while its bytes move.
#![cfg(feature = "iroh")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[path = "../../hf-transport-relay/tests/slow/proxy.rs"]
mod proxy;

use std::fs;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use common::{
    CHILD, Relay, Restartable, WAITING, delivered, needs_multicast, paired_cores, paired_cores_on,
    pipe_only, run_child, state_of, until,
};
use hf_core::api::{Core, Event, FileSource};
use hf_core::control::{self, Reply};
use hf_core::state::{self, FileStore, Store};
use hf_core::vault::FileVault;
use hf_delivery::SendState;
use proxy::{STOPPED, Speed, front, slow_proxy};

/// Longer than the 10 s the direct path takes to give up.
const LIMIT: &str = "12";
const SIZE: usize = 16 * 1024 * 1024;
/// A chunk takes 16 s.
const SLOW: u64 = 1024 * 1024;

/// Whether this is the process that runs the test `name`: the limit is set for a whole one.
fn in_child(name: &str, no_lan: &str) -> bool {
    let child = std::env::var_os(CHILD).is_some();
    if !child {
        let envs = [
            (CHILD, "1"),
            ("HF_TEST_STALL_SECS", LIMIT),
            ("HF_TEST_NO_LAN", no_lan),
        ];
        run_child(name, &envs);
    }
    child
}

/// Two started homes with only the relay between them, behind a proxy.
async fn homes() -> (Core, Core, Relay, Speed) {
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
    (a, b, relay, speed)
}

/// Sends one chunk from `a`; returns its id once some of it, and not all, has left.
async fn send_a_chunk(a: &Core, relay: &Relay) -> String {
    let path = relay.homes.path().join("big");
    fs::write(&path, vec![7u8; SIZE]).unwrap();
    let id = a.send_files("b", vec![FileSource::Path(path)]).await;
    let id = id.unwrap();
    until(a, &id, |s| matches!(s, SendState::Sending(51..=99))).await;
    id
}

/// Sends one chunk, checks that it arrives at the first try and says how long it took to arrive.
async fn arrives(a: &Core, b: &Core, relay: &mut Relay) -> Duration {
    let id = send_a_chunk(a, relay).await;
    let start = Instant::now();
    until(a, &id, delivered).await;
    let took = start.elapsed();
    let told: Vec<SendState> = relay
        .a_events
        .waiting()
        .into_iter()
        .filter_map(state)
        .collect();
    assert!(!told.contains(&WAITING), "{told:?}");
    let got = fs::metadata(relay.homes.path().join("b/inbox/big")).unwrap();
    assert_eq!(got.len(), SIZE as u64);
    a.stop().await;
    b.stop().await;
    took
}

/// Nothing told since the last look said that the other device is off.
fn never_waited(relay: &mut Relay) {
    let told = relay.a_events.waiting().into_iter().filter_map(state);
    let told: Vec<SendState> = told.collect();
    assert!(!told.contains(&WAITING), "{told:?}");
}

fn state(event: Event) -> Option<SendState> {
    match event {
        Event::Transfer(transfer) => Some(transfer.state),
        _ => None,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_arrives_from_a_slow_sender() {
    if !in_child("a_file_arrives_from_a_slow_sender", "1") {
        return;
    }
    let (a, b, mut relay, speed) = homes().await;
    speed.up.store(SLOW, Relaxed);
    let took = arrives(&a, &b, &mut relay).await;
    assert!(took > Duration::from_secs(13), "only {took:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_arrives_at_a_slow_receiver() {
    if !in_child("a_file_arrives_at_a_slow_receiver", "1") {
        return;
    }
    let (a, b, mut relay, speed) = homes().await;
    speed.down.store(SLOW, Relaxed);
    let took = arrives(&a, &b, &mut relay).await;
    assert!(took > Duration::from_secs(13), "only {took:?}");
}

/// A stolen computer cannot keep its way in open by sending without a pause.
#[tokio::test(flavor = "multi_thread")]
async fn a_removed_device_is_cut_in_the_middle_of_a_transfer() {
    let (a, b, relay, speed) = homes().await;
    speed.up.store(8 * SLOW, Relaxed);
    let path = relay.homes.path().join("long");
    fs::write(&path, vec![7u8; 3 * SIZE]).unwrap();
    let id = a.send_files("b", vec![FileSource::Path(path)]).await;
    // One chunk of three is there, and the second one on its way.
    until(&a, &id.unwrap(), |s| {
        matches!(s, SendState::Sending(40..=90))
    })
    .await;
    let from = b.destinations().remove(0).id;
    b.remove_destination(&from).await.unwrap();
    // Without the cut the rest is there in some 20 s.
    tokio::time::sleep(Duration::from_secs(40)).await;
    assert!(!relay.homes.path().join("b/inbox/long").exists());
    a.stop().await;
    b.stop().await;
}

/// `b` takes the chunk by iroh as slowly as it writes it down.
#[tokio::test(flavor = "multi_thread")]
async fn a_chunk_goes_slowly_by_the_direct_path() {
    let name = "a_chunk_goes_slowly_by_the_direct_path";
    if !in_child(name, "") || !needs_multicast(name).await {
        return;
    }
    let (a, _b, mut relay) = paired_cores().await;
    let home = relay.homes.path().join("b");
    let vault = Arc::new(FileVault::new(home.join("master.key")));
    let state = FileStore::new(home, vault).load().unwrap();
    let direct = hf_core::net::bind(&state).await.unwrap();
    a.start().await;
    let taking = tokio::spawn(async move {
        let (mut heads, mut chunk) = (0, direct.accept().await.unwrap());
        while chunk.header.n == 0 {
            let mut bytes = Vec::new();
            chunk.copy_to(&mut bytes).await.unwrap();
            // The card `a` greets with is no head.
            let said = control::open(&state, &bytes, state::now());
            heads += u8::from(!matches!(said, Ok((_, Reply::Card(_)))));
            chunk = direct.accept().await.unwrap();
        }
        assert_eq!(heads, 1);
        let (mut fast, slow) = tokio::io::duplex(64 * 1024);
        tokio::spawn(proxy::copy(slow, tokio::io::sink(), Arc::new(SLOW.into())));
        let start = Instant::now();
        let taken = chunk.copy_to(&mut fast).await.unwrap();
        (taken, start.elapsed(), direct)
    });
    send_a_chunk(&a, &relay).await;
    relay.a_events.waiting();
    let (taken, took, _direct) = taking.await.unwrap();
    assert!(taken >= SIZE as u64);
    assert!(took > Duration::from_secs(13), "only {took:?}");
    never_waited(&mut relay);
    a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_whose_bytes_stop_waits_again() {
    if !in_child("a_send_whose_bytes_stop_waits_again", "1") {
        return;
    }
    let (a, b, relay, speed) = homes().await;
    speed.up.store(SLOW, Relaxed);
    let id = send_a_chunk(&a, &relay).await;
    speed.up.store(STOPPED, Relaxed);
    until(&a, &id, |s| *s == WAITING).await;
    assert_eq!(state_of(&a, &id), WAITING);
    a.stop().await;
    b.stop().await;
}

/// The push goes on: when the network is back, its bytes do too, at the same try.
#[tokio::test(flavor = "multi_thread")]
async fn a_send_whose_bytes_stop_is_on_its_way_no_more_until_they_move() {
    let name = "a_send_whose_bytes_stop_is_on_its_way_no_more_until_they_move";
    if !in_child(name, "1") {
        return;
    }
    let (a, b, mut relay, speed) = homes().await;
    speed.up.store(SLOW, Relaxed);
    let id = send_a_chunk(&a, &relay).await;
    speed.up.store(STOPPED, Relaxed);
    let start = Instant::now();
    until(&a, &id, |s| *s == WAITING).await;
    // Well before the limit that ends the push.
    assert!(
        start.elapsed() < Duration::from_secs(8),
        "{:?}",
        start.elapsed()
    );
    relay.a_events.waiting();
    speed.up.store(8 * SLOW, Relaxed);
    until(&a, &id, delivered).await;
    let told = relay.a_events.waiting().into_iter().find_map(state);
    assert!(matches!(told, Some(SendState::Sending(51..))), "{told:?}");
    a.stop().await;
    b.stop().await;
}
