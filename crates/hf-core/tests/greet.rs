//! A device that comes back says so: what waited for it goes at once, though the sender's queue looks again
//! only in ten minutes. By the relay alone, as with a sender whose firewall lets nobody in.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[allow(dead_code)]
#[path = "../../hf-transport-relay/tests/slow/proxy.rs"]
mod proxy;

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::{Duration, Instant};

use common::{
    CHILD, Relay, Restartable, WAITING, delivered, options, paired_cores_on, pipe_only, run_child,
    send, state_of, until,
};
use hf_core::api::{Core, FileSource};
use hf_core::state::PairKind;
use proxy::{Speed, front, slow_proxy};
use tokio::io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use tokio::time::{sleep, timeout};

/// What "at once" allows: the direct try of a push, 10 s where it finds nobody, and then the relay.
const SOON: Duration = Duration::from_secs(15);
/// The same when a push was under way: it ends its own direct try first.
const UNDER_WAY: Duration = Duration::from_secs(25);
/// Greetings and their `ack`s are over.
const QUIET: Duration = Duration::from_secs(12);

/// Whether this is the child, where the test runs; if not, runs it.
fn child(name: &str, more: &[(&str, &str)]) -> bool {
    if std::env::var_os(CHILD).is_some() {
        return true;
    }
    let mut envs = vec![(CHILD, "1"), ("HF_TEST_NO_LAN", "1")];
    envs.extend(more);
    run_child(name, &envs);
    false
}

const FAR: (&str, &str) = ("HF_TEST_QUEUE_SECS", "600");

/// Two homes with only the relay between them, and what goes through it.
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
        sleep(Duration::from_millis(20)).await;
    }
    sleep(QUIET).await;
    (a, b, relay, speed)
}

fn reopened(home: &Path) -> Core {
    let (options, _) = options(home);
    Core::open(options).unwrap()
}

/// The sends `ids` of `a` arrive once each at `name`, and no later than `limit`.
async fn arrive(a: &Core, ids: &[String], relay: &Relay, name: &str, limit: Duration) {
    let start = Instant::now();
    for id in ids {
        until(a, id, delivered).await;
    }
    let took = start.elapsed();
    assert!(took < limit, "{took:?}");
    sleep(Duration::from_secs(2)).await;
    assert_eq!(inbox(relay, name), ids.len());
}

fn inbox(relay: &Relay, name: &str) -> usize {
    let inbox = fs::read_dir(relay.homes.path().join(name).join("inbox"));
    inbox.map_or(0, |files| {
        files
            .filter(|f| f.as_ref().unwrap().path().is_file())
            .count()
    })
}

async fn two_wait(a: &Core, relay: &Relay) -> Vec<String> {
    let ids = vec![send(relay, a, "one").await.0, send(relay, a, "two").await.0];
    for id in &ids {
        until(a, id, |s| *s == WAITING).await;
    }
    ids
}

#[tokio::test(flavor = "multi_thread")]
async fn two_sends_go_when_the_receiver_starts_again() {
    if !child("two_sends_go_when_the_receiver_starts_again", &[FAR]) {
        return;
    }
    let (a, b, relay, _speed) = homes().await;
    b.stop().await;
    drop(b);
    let ids = two_wait(&a, &relay).await;
    // Their first tries are over: only a word of the other wakes them.
    sleep(QUIET).await;
    assert!(ids.iter().all(|id| state_of(&a, id) == WAITING));
    let b = reopened(&relay.homes.path().join("b"));
    b.start().await;
    arrive(&a, &ids, &relay, "b", SOON).await;
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_whose_waits_have_doubled_goes_too() {
    let name = "a_send_whose_waits_have_doubled_goes_too";
    if !child(name, &[("HF_TEST_QUEUE_SECS", "3")]) {
        return;
    }
    let (a, b, relay, _speed) = homes().await;
    b.stop().await;
    drop(b);
    let ids = two_wait(&a, &relay).await;
    // Looks at 3, 9, 21, 45 and 93 s: the next is 36 s off, and the last is over.
    sleep(Duration::from_secs(57)).await;
    assert!(ids.iter().all(|id| state_of(&a, id) == WAITING));
    let b = reopened(&relay.homes.path().join("b"));
    b.start().await;
    arrive(&a, &ids, &relay, "b", SOON).await;
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_that_start_together_each_get_what_the_other_has() {
    let name = "two_that_start_together_each_get_what_the_other_has";
    if !child(name, &[FAR]) {
        return;
    }
    let (a, b, relay, speed) = homes().await;
    let (a_home, b_home) = (relay.homes.path().join("a"), relay.homes.path().join("b"));
    b.stop().await;
    drop(b);
    let to_b = send(&relay, &a, "for b").await.0;
    until(&a, &to_b, |s| *s == WAITING).await;
    a.stop().await;
    drop(a);
    let b = reopened(&b_home);
    b.start().await;
    let path = relay.homes.path().join("for a");
    fs::write(&path, "for a").unwrap();
    let to_a = b.send_files("a", vec![FileSource::Path(path)]).await;
    let to_a = to_a.unwrap();
    until(&b, &to_a, |s| *s == WAITING).await;
    b.stop().await;
    drop(b);
    let (a, b) = (reopened(&a_home), reopened(&b_home));
    tokio::join!(a.start(), b.start());
    tokio::join!(
        arrive(&a, std::slice::from_ref(&to_b), &relay, "b", UNDER_WAY),
        arrive(&b, std::slice::from_ref(&to_a), &relay, "a", UNDER_WAY),
    );
    sleep(QUIET).await;
    let puts = speed.puts.lock().unwrap().len();
    sleep(QUIET).await;
    assert_eq!(
        speed.puts.lock().unwrap().len(),
        puts,
        "they go on greeting"
    );
    assert_eq!((inbox(&relay, "a"), inbox(&relay, "b")), (1, 1));
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn one_that_opens_and_rests_all_the_time_greets_once() {
    let name = "one_that_opens_and_rests_all_the_time_greets_once";
    if !child(name, &[FAR]) {
        return;
    }
    let (a, b, _relay, speed) = homes().await;
    // With the other there, and with nobody there.
    for there in [true, false] {
        if !there {
            a.stop().await;
        }
        let puts = speed.puts.lock().unwrap().len();
        for _ in 0..5 {
            b.stop().await;
            b.start().await;
            b.start().await;
            sleep(Duration::from_secs(2)).await;
        }
        sleep(QUIET).await;
        let puts = speed.puts.lock().unwrap()[puts..].to_vec();
        assert!(puts.is_empty(), "{there}: {puts:?}");
    }
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_is_greeted_at_each_start_until_the_relation_ends() {
    let name = "a_person_is_greeted_at_each_start_until_the_relation_ends";
    if !child(name, &[FAR]) {
        return;
    }
    let (a, b, _relay, speed) = homes().await;
    for (ended, greeted) in [(false, true), (true, false)] {
        b.stop().await;
        let edit = b.edit_state(|state| {
            state.devices[0].kind = PairKind::Person;
            state.devices[0].ended_by_peer = ended;
        });
        edit.await.unwrap();
        let puts = speed.puts.lock().unwrap().len();
        b.start().await;
        sleep(QUIET).await;
        let puts = speed.puts.lock().unwrap()[puts..].to_vec();
        assert_eq!(!puts.is_empty(), greeted, "ended: {ended}, {puts:?}");
    }
    a.stop().await;
    b.stop().await;
}

/// The network of the second home that connected, in front of the relay: only its live connection is cut.
#[derive(Default)]
struct Wire {
    down: AtomicBool,
    cut: Notify,
}

async fn carry(mut near: TcpStream, to: std::net::SocketAddr, wire: Arc<Wire>) {
    let mut first = [0; 1024];
    let Ok(n) = near.read(&mut first).await else {
        return;
    };
    let live = first[..n].starts_with(b"GET /v1/live");
    if live && wire.down.load(SeqCst) {
        return;
    }
    let mut far = TcpStream::connect(to).await.unwrap();
    far.write_all(&first[..n]).await.unwrap();
    tokio::select! {
        _ = copy_bidirectional(&mut near, &mut far) => {}
        () = wire.cut.notified(), if live => {}
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn two_sends_go_when_the_receiver_gets_its_network_back() {
    let name = "two_sends_go_when_the_receiver_gets_its_network_back";
    // Long after its last greeting.
    if !child(name, &[FAR, ("HF_TEST_GREET_SECS", "1")]) {
        return;
    }
    let front = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", front.local_addr().unwrap());
    let server = Restartable::start_behind(url);
    let (wire, to) = (Arc::new(Wire::default()), server.addr);
    let carried = Arc::clone(&wire);
    tokio::spawn(async move {
        while let Ok((near, _)) = front.accept().await {
            tokio::spawn(carry(near, to, Arc::clone(&carried)));
        }
    });
    let (a, b, relay) = paired_cores_on(server).await;
    // The first to wait for the cut is the first cut.
    for (core, live) in [(&b, 1), (&a, 2)] {
        pipe_only(core, &relay.server.url).await;
        core.start().await;
        while relay.server.live_connections() < live {
            sleep(Duration::from_millis(20)).await;
        }
        sleep(Duration::from_secs(1)).await;
    }
    sleep(QUIET).await;
    wire.down.store(true, SeqCst);
    wire.cut.notify_one();
    let gone = async {
        while b.diagnostics().relay_connected {
            sleep(Duration::from_millis(20)).await;
        }
    };
    timeout(SOON, gone).await.expect("the receiver was not cut");
    let ids = two_wait(&a, &relay).await;
    sleep(QUIET).await;
    assert!(ids.iter().all(|id| state_of(&a, id) == WAITING));
    wire.down.store(false, SeqCst);
    // As the system tells of a network.
    b.start().await;
    arrive(&a, &ids, &relay, "b", SOON).await;
    a.stop().await;
    b.stop().await;
}
