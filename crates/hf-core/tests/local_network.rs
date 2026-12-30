//! Two paired homes on one network find each other without the relay.
// Every test here is about the direct path, which a build without iroh does not have.
#![cfg(feature = "iroh")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[path = "../../hf-transport-relay/tests/slow/proxy.rs"]
mod proxy;

use std::net::SocketAddr;
use std::path::Path;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use common::{
    Relay, Restartable, delivered, needs_multicast, options, paired_cores, paired_cores_on, send,
    until,
};
use hf_core::api::{Core, NoteInput, RelayConfig};
use hf_relay::config::Config;
use hf_relay::state::{Clock, State};
use proxy::{STOPPED, front, slow_proxy};

/// Opens `home` again, waiting at most 10 s for the old core's tasks to free its lock.
async fn reopen(home: &Path) -> Core {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match Core::open(options(home).0) {
            Ok(core) => return core,
            Err(error) if Instant::now() >= deadline => panic!("{error}"),
            Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
        }
    }
}

/// Stops the relay, then opens both homes again without the old cores; with `iroh_relay`, both homes
/// name it first.
async fn relay_off(iroh_relay: Option<&str>) -> (Core, Core, Relay) {
    let (a, b, mut relay) = paired_cores().await;
    if let Some(url) = iroh_relay {
        let config = RelayConfig {
            url: relay.server.url.clone(),
            dev: true,
            pin_cert: None,
            iroh_relay: Some(url.into()),
            iroh_pin_cert: None,
        };
        a.set_relay(config.clone()).await.unwrap();
        b.set_relay(config).await.unwrap();
    }
    relay.server.stop();
    drop(a);
    drop(b);
    let a = reopen(&relay.homes.path().join("a")).await;
    let b = reopen(&relay.homes.path().join("b")).await;
    (a, b, relay)
}

/// An iroh relay nobody answers at.
const NO_IROH_RELAY: &str = "http://127.0.0.1:9";

/// The address of the stopped relay.
fn relay_addr(relay: &Relay) -> SocketAddr {
    relay
        .server
        .url
        .strip_prefix("http://")
        .unwrap()
        .parse()
        .unwrap()
}

/// A relay answering every request `502 Bad Gateway` with an empty body.
async fn error_relay(addr: SocketAddr) -> tokio::task::JoinHandle<()> {
    let listener = tokio::net::TcpListener::bind(addr).await.unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 1024];
                let _ = tokio::io::AsyncReadExt::read(&mut stream, &mut buf).await;
                let _ = tokio::io::AsyncWriteExt::write_all(
                    &mut stream,
                    b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await;
            });
        }
    })
}

/// A relay that accepts connections and never answers.
async fn silent_relay(addr: SocketAddr) -> tokio::task::JoinHandle<()> {
    let listener = tokio::net::TcpListener::bind(addr).await.unwrap();
    tokio::spawn(async move {
        let mut open = Vec::new();
        while let Ok((stream, _)) = listener.accept().await {
            open.push(stream);
        }
    })
}

/// A real relay at `addr` that refuses every registration, as a rate limit does: an error frame.
async fn refusing_relay(addr: SocketAddr) -> tokio::task::JoinHandle<()> {
    let mut config = Config {
        origin: format!("http://{addr}"),
        ..Config::default()
    };
    config.pow.bits = 4;
    config.pow.memory_kib = 8;
    config.limits.registrations_per_ip_hour = 0;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let state = State::new(config, Clock::manual(now.as_secs()).0).unwrap();
    let listener = tokio::net::TcpListener::bind(addr).await.unwrap();
    tokio::spawn(async move {
        let _ = hf_relay::serve(listener, state).await;
    })
}

/// Sends `name` from `a` to `b` and checks it is delivered and in `b`'s inbox.
async fn file_arrives(a: &Core, relay: &Relay, name: &str) {
    let (id, _) = send(relay, a, name).await;
    until(a, &id, delivered).await;
    let got = std::fs::read(relay.homes.path().join("b/inbox").join(name)).unwrap();
    assert_eq!(got, name.as_bytes());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_arrives_with_the_relay_off() {
    if !needs_multicast("a_file_arrives_with_the_relay_off").await {
        return;
    }
    let (a, b, relay) = relay_off(None).await;
    a.start().await;
    b.start().await;
    file_arrives(&a, &relay, "local.txt").await;
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_arrives_with_the_relay_off() {
    if !needs_multicast("a_link_arrives_with_the_relay_off").await {
        return;
    }
    let (a, b, _relay) = relay_off(None).await;
    a.start().await;
    b.start().await;
    let url = "https://example.org/local";
    let id = a.send_note("b", NoteInput::Link(url.into())).await.unwrap();
    let seen = tokio::time::timeout(Duration::from_mins(1), async {
        loop {
            if let Some(link) = b.note_link(&id) {
                return link;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("a link in b's history within 60 s");
    assert_eq!(seen, url);
    until(&a, &id, delivered).await;
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_arrives_with_the_iroh_relay_off_too() {
    if !needs_multicast("a_file_arrives_with_the_iroh_relay_off_too").await {
        return;
    }
    let (a, b, relay) = relay_off(Some(NO_IROH_RELAY)).await;
    a.start().await;
    b.start().await;
    file_arrives(&a, &relay, "local-iroh.txt").await;
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_relay_is_used_again_when_it_comes_back() {
    let (a, b, mut relay) = relay_off(None).await;
    a.start().await;
    b.start().await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(relay.server.live_connections(), 0);
    relay.server.restart();
    let reached = tokio::time::timeout(Duration::from_mins(1), async {
        while relay.server.live_connections() != 2 {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await;
    assert!(
        reached.is_ok(),
        "live connections stay {}",
        relay.server.live_connections()
    );
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_relay_that_answers_errors_does_not_stop_the_direct_path() {
    let name = "a_relay_that_answers_errors_does_not_stop_the_direct_path";
    if !needs_multicast(name).await {
        return;
    }
    let (a, b, relay) = relay_off(None).await;
    let server = error_relay(relay_addr(&relay)).await;
    a.start().await;
    b.start().await;
    file_arrives(&a, &relay, "first.txt").await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    file_arrives(&a, &relay, "second.txt").await;
    a.stop().await;
    b.stop().await;
    server.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_relay_that_refuses_does_not_stop_the_direct_path() {
    let name = "a_relay_that_refuses_does_not_stop_the_direct_path";
    if !needs_multicast(name).await {
        return;
    }
    let (a, b, relay) = relay_off(None).await;
    let server = refusing_relay(relay_addr(&relay)).await;
    a.start().await;
    b.start().await;
    file_arrives(&a, &relay, "first.txt").await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    file_arrives(&a, &relay, "second.txt").await;
    a.stop().await;
    b.stop().await;
    server.abort();
}

/// Two files, one after the other, each delivered within 3 s of the user's tap.
async fn two_files_arrive_at_once(a: &Core, relay: &Relay) {
    for name in ["first.txt", "second.txt"] {
        let tapped = Instant::now();
        file_arrives(a, relay, name).await;
        let took = tapped.elapsed();
        assert!(took < Duration::from_secs(3), "{name} took {took:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_silent_relay_does_not_hold_up_the_direct_path() {
    let name = "a_silent_relay_does_not_hold_up_the_direct_path";
    if !needs_multicast(name).await {
        return;
    }
    let (a, b, relay) = relay_off(None).await;
    let server = silent_relay(relay_addr(&relay)).await;
    a.start().await;
    b.start().await;
    // Time for them to find each other.
    tokio::time::sleep(Duration::from_secs(8)).await;
    two_files_arrive_at_once(&a, &relay).await;
    a.stop().await;
    b.stop().await;
    server.abort();
}

/// The live connections stay open, and nothing goes or comes any more.
#[tokio::test(flavor = "multi_thread")]
async fn a_relay_that_goes_silent_does_not_hold_up_the_direct_path() {
    let name = "a_relay_that_goes_silent_does_not_hold_up_the_direct_path";
    if !needs_multicast(name).await {
        return;
    }
    let (socket, addr) = front();
    let server = Restartable::start_behind(format!("http://{addr}"));
    let speed = slow_proxy(socket, server.addr);
    let (a, b, relay) = paired_cores_on(server).await;
    a.start().await;
    b.start().await;
    tokio::time::sleep(Duration::from_secs(8)).await;
    assert_eq!(relay.server.live_connections(), 2);
    speed.up.store(STOPPED, Relaxed);
    speed.down.store(STOPPED, Relaxed);
    two_files_arrive_at_once(&a, &relay).await;
    a.stop().await;
    b.stop().await;
}
