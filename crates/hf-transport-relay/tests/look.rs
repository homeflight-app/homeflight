//! `look_now`: what a nudge does to a pause, to a try that hangs and to a connection nobody answers on.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::time::{Duration, Instant};

use common::{config, keys, rig, wait_for};
use hf_transport_relay::{Event, RelayClient, RelayConfig};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::Receiver;
use tokio::time::{sleep, timeout};

const SOON: Duration = Duration::from_secs(2);

/// The way to the relay, as a network that goes: it says nothing when it does.
#[derive(Default)]
struct Way {
    /// While set, a new connection is closed at once.
    refuses: AtomicBool,
    /// While set, a new connection says "too many".
    busy: AtomicBool,
    /// While set, a new connection is mute for good.
    mute: AtomicBool,
    /// While set, a new connection takes 3 s to go through.
    slow: AtomicBool,
    /// While set, one that was slow to go through is closed then.
    late: AtomicBool,
    /// Every connection made before the last change of this is mute for good.
    age: AtomicUsize,
    /// The connections made, a `GET /v1/capabilities` too.
    made: AtomicUsize,
}

async fn way(relay: SocketAddr) -> (SocketAddr, Arc<Way>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let way = Arc::new(Way::default());
    let ways = Arc::clone(&way);
    tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            ways.made.fetch_add(1, SeqCst);
            if !ways.refuses.load(SeqCst) {
                tokio::spawn(pass(client, relay, Arc::clone(&ways)));
            }
        }
    });
    (addr, way)
}

async fn pass(mut client: TcpStream, relay: SocketAddr, way: Arc<Way>) {
    let (age, mute) = (way.age.load(SeqCst), way.mute.load(SeqCst));
    let mut asked = [0u8; 16384];
    let mut said = [0u8; 16384];
    if way.busy.load(SeqCst) {
        _ = client.read(&mut asked).await;
        let no = b"HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\n\r\n";
        _ = client.write_all(no).await;
        return;
    }
    if way.slow.load(SeqCst) {
        sleep(Duration::from_secs(3)).await;
        if way.late.load(SeqCst) {
            return;
        }
    }
    let mut relay = TcpStream::connect(relay).await.unwrap();
    loop {
        let (from, to, n) = tokio::select! {
            n = client.read(&mut asked) => (&asked, &mut relay, n),
            n = relay.read(&mut said) => (&said, &mut client, n),
        };
        if mute || way.age.load(SeqCst) != age {
            // Neither the bytes nor the end pass.
            std::future::pending::<()>().await;
        }
        let Ok(n @ 1..) = n else { return };
        if to.write_all(&from[..n]).await.is_err() {
            return;
        }
    }
}

/// The waits of a phone, which no test sees the end of.
fn patient(addr: SocketAddr) -> RelayConfig {
    let mut config = config(addr);
    config.reconnect_min = Duration::from_millis(100);
    config.reconnect_max = Duration::from_mins(1);
    config
}

async fn connected(events: &mut Receiver<Event>) {
    wait_for(events, |e| matches!(e, Event::Connected(_))).await;
}

/// Connects, cuts the way and waits until the pause between two tries is longer than a test.
async fn paused(way: &Way, client: &RelayClient, events: &mut Receiver<Event>) {
    connected(events).await;
    way.refuses.store(true, SeqCst);
    way.age.fetch_add(1, SeqCst);
    client.look_now();
    wait_for(events, |e| matches!(e, Event::Disconnected)).await;
    while way.made.load(SeqCst) < 9 {
        sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_nudge_ends_the_pause() {
    let r = rig(|_| {}).await;
    let (addr, way) = way(r.addr).await;
    let (client, mut events) = RelayClient::connect(patient(addr), keys(1)).await.unwrap();
    paused(&way, &client, &mut events).await;
    way.refuses.store(false, SeqCst);
    // The pause it is in is at least 3 s long.
    client.look_now();
    timeout(SOON, connected(&mut events)).await.unwrap();
}

/// The app comes to the front just as a try fails.
#[tokio::test]
async fn a_nudge_during_a_try_that_fails_brings_the_next_one() {
    let r = rig(|_| {}).await;
    let (addr, way) = way(r.addr).await;
    let (client, mut events) = RelayClient::connect(patient(addr), keys(1)).await.unwrap();
    way.slow.store(true, SeqCst);
    paused(&way, &client, &mut events).await;
    // The try after this pause hangs for 3 s and is then refused.
    way.late.store(true, SeqCst);
    way.refuses.store(false, SeqCst);
    let made = way.made.load(SeqCst);
    while way.made.load(SeqCst) == made {
        sleep(Duration::from_millis(20)).await;
    }
    client.look_now();
    way.slow.store(false, SeqCst);
    timeout(Duration::from_secs(3) + SOON, connected(&mut events))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_mute_connection_is_left_after_a_nudge() {
    let r = rig(|_| {}).await;
    let (addr, way) = way(r.addr).await;
    let (client, mut events) = RelayClient::connect(patient(addr), keys(1)).await.unwrap();
    connected(&mut events).await;
    // One that answers stays.
    client.look_now();
    let left = timeout(Duration::from_secs(7), events.recv()).await;
    assert!(left.is_err(), "{left:?}");
    way.age.fetch_add(1, SeqCst);
    let start = Instant::now();
    client.look_now();
    timeout(Duration::from_secs(7), connected(&mut events))
        .await
        .unwrap();
    assert!(start.elapsed() > Duration::from_secs(4));
}

#[tokio::test]
async fn a_try_that_hangs_is_left_after_a_nudge() {
    let r = rig(|_| {}).await;
    let (addr, way) = way(r.addr).await;
    way.mute.store(true, SeqCst);
    let (client, mut events) =
        RelayClient::connect_background(patient(addr), keys(1), &[]).unwrap();
    sleep(Duration::from_millis(1500)).await;
    assert_eq!(way.made.load(SeqCst), 1);
    way.mute.store(false, SeqCst);
    client.look_now();
    timeout(Duration::from_secs(5) + SOON, connected(&mut events))
        .await
        .unwrap();
}

/// The live connection takes 3 s, and so does the one that asks for the capabilities.
#[tokio::test]
async fn nudges_do_not_cut_a_try_on_a_slow_line() {
    let r = rig(|_| {}).await;
    let (addr, way) = way(r.addr).await;
    way.slow.store(true, SeqCst);
    let (client, mut events) =
        RelayClient::connect_background(patient(addr), keys(1), &[]).unwrap();
    let nudges = async {
        loop {
            sleep(Duration::from_secs(1)).await;
            client.look_now();
        }
    };
    tokio::select! {
        () = connected(&mut events) => {}
        () = nudges => {}
    }
    assert_eq!(way.made.load(SeqCst), 2);
}

#[tokio::test]
async fn many_nudges_make_few_tries() {
    let r = rig(|_| {}).await;
    let (addr, way) = way(r.addr).await;
    let (client, mut events) = RelayClient::connect(patient(addr), keys(1)).await.unwrap();
    paused(&way, &client, &mut events).await;
    let before = way.made.load(SeqCst);
    let start = Instant::now();
    while start.elapsed() < SOON {
        client.look_now();
        sleep(Duration::from_millis(10)).await;
    }
    let tries = way.made.load(SeqCst) - before;
    // The least pause is 50 to 100 ms; without it there would be one each 10 ms.
    assert!((5..=41).contains(&tries), "{tries} tries");
}

#[tokio::test]
async fn a_relay_that_says_too_many_is_not_hurried() {
    let r = rig(|_| {}).await;
    let (addr, way) = way(r.addr).await;
    let (client, mut events) = RelayClient::connect(patient(addr), keys(1)).await.unwrap();
    way.busy.store(true, SeqCst);
    paused(&way, &client, &mut events).await;
    way.refuses.store(false, SeqCst);
    let before = way.made.load(SeqCst);
    let began = Instant::now();
    // The first may still end the pause that a refused try left.
    for _ in 0..30 {
        client.look_now();
        sleep(Duration::from_millis(100)).await;
    }
    let tries = way.made.load(SeqCst) - before;
    // Two a second at most; a busy computer takes more than the three seconds.
    let most = usize::try_from(began.elapsed().as_millis() / 500).unwrap();
    assert!((1..=most).contains(&tries), "{tries} tries, {most} at most");
}
