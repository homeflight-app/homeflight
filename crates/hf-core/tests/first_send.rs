//! A send where no direct path opens does not wait for it: neither to a device the relay says is there nor to
//! one that comes back meanwhile. And a new pairing leaves the endpoint open.
#![cfg(feature = "iroh")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[path = "../../hf-transport-relay/tests/slow/proxy.rs"]
mod proxy;

use std::net::Ipv4Addr;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use common::{
    CHILD, Relay, delivered, device, join_by_code, paired_cores, pipe_only, run_child, send, until,
};
use hf_core::api::{Core, FileSource, PairingStep, RelayConfig};
use iroh_relay::server::{RelayConfig as IrohConfig, Server, ServerConfig};
use proxy::{STOPPED, front, slow_proxy};

/// Whether this is the process that runs the test `name`, where nothing is heard on the local network.
fn in_child(name: &str) -> bool {
    let child = std::env::var_os(CHILD).is_some();
    if !child {
        run_child(name, &[(CHILD, "1"), ("HF_TEST_NO_LAN", "1")]);
    }
    child
}

/// Two homes with only the relay's pipe between them.
async fn homes() -> (Core, Core, Relay) {
    let (a, b, relay) = paired_cores().await;
    for core in [&a, &b] {
        pipe_only(core, &relay.server.url).await;
    }
    (a, b, relay)
}

async fn connected(core: &Core) {
    while !core.diagnostics().relay_connected {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_that_is_there_is_not_kept_waiting_for_a_direct_path() {
    if !in_child("a_device_that_is_there_is_not_kept_waiting_for_a_direct_path") {
        return;
    }
    let (a, b, relay) = homes().await;
    a.start().await;
    b.start().await;
    connected(&a).await;
    connected(&b).await;
    let start = Instant::now();
    let (id, _) = send(&relay, &a, "photo").await;
    until(&a, &id, delivered).await;
    let took = start.elapsed();
    assert!(took < Duration::from_secs(10), "{took:?}");
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn one_that_comes_back_ends_the_wait_for_a_direct_path() {
    if !in_child("one_that_comes_back_ends_the_wait_for_a_direct_path") {
        return;
    }
    let (a, b, relay) = homes().await;
    a.start().await;
    connected(&a).await;
    let start = Instant::now();
    let (id, _) = send(&relay, &a, "photo").await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    b.start().await;
    until(&a, &id, delivered).await;
    let took = start.elapsed();
    assert!(took < Duration::from_secs(10), "{took:?}");
    a.stop().await;
    b.stop().await;
}

/// A photo-sized file from `a` to `b`, until it arrived; how much of it `a` has sent by the relay's pipe.
async fn photo(a: &Core, relay: &Relay, name: &str) -> u64 {
    const PHOTO: usize = 2 * 1024 * 1024;
    let before = a.diagnostics().relay_bytes;
    let path = relay.homes.path().join(name);
    std::fs::write(&path, vec![7; PHOTO]).unwrap();
    let id = a.send_files("b", vec![FileSource::Path(path)]).await;
    until(a, &id.unwrap(), delivered).await;
    a.diagnostics().relay_bytes - before
}

/// The direct path, found through an iroh relay that answers nothing for the first 4 s, is there for the
/// second photo though the first one did not wait for it.
#[tokio::test(flavor = "multi_thread")]
async fn a_direct_path_that_was_late_carries_the_next_send() {
    if !in_child("a_direct_path_that_was_late_carries_the_next_send") {
        return;
    }
    let mut config = ServerConfig::default();
    config.relay = Some(IrohConfig::new((Ipv4Addr::LOCALHOST, 0)));
    let server = Server::spawn(config).await.unwrap();
    let (socket, addr) = front();
    let speed = slow_proxy(socket, server.http_addr().unwrap());
    let (a, b, relay) = paired_cores().await;
    for core in [&a, &b] {
        let config = RelayConfig {
            url: relay.server.url.clone(),
            dev: true,
            pin_cert: None,
            iroh_relay: Some(format!("http://{addr}")),
            iroh_pin_cert: None,
        };
        core.set_relay(config).await.unwrap();
        core.start().await;
        connected(core).await;
    }
    // Both are at the iroh relay by then.
    tokio::time::sleep(Duration::from_secs(2)).await;
    speed.up.store(STOPPED, Relaxed);
    let opened = async {
        tokio::time::sleep(Duration::from_secs(4)).await;
        speed.up.store(0, Relaxed);
        // The dial goes on by itself, with nothing to send.
        tokio::time::sleep(Duration::from_secs(5)).await;
    };
    let (first, ()) = tokio::join!(photo(&a, &relay, "first"), opened);
    assert!(first > 1024 * 1024, "the pipe took only {first}");
    // The iroh relay stops again: only a connection that is there already goes direct.
    speed.up.store(STOPPED, Relaxed);
    let second = photo(&a, &relay, "second").await;
    assert!(second < 1024 * 1024, "the pipe took {second}");
    a.stop().await;
    b.stop().await;
}

async fn port(core: &Core) -> u16 {
    loop {
        if let Some(said) = core.lan_announcement() {
            return said.port;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_device_does_not_close_the_endpoint() {
    let (a, b, mut relay) = paired_cores().await;
    a.start().await;
    let before = port(&a).await;
    let home = relay.homes.path().join("c");
    let (c, mut c_steps) = device(&home, "c", &relay.server.url).await;
    let (a_id, c_id) = join_by_code(&a, &mut relay.a_events, &c).await;
    for (core, id, steps) in [(&a, a_id, &mut relay.a_events), (&c, c_id, &mut c_steps)] {
        let step = steps.next().await;
        assert!(matches!(step, PairingStep::Emojis { .. }), "{step:?}");
        core.pair_confirm(&id, true);
    }
    for steps in [&mut relay.a_events, &mut c_steps] {
        let step = steps.next().await;
        assert!(matches!(step, PairingStep::Paired { .. }), "{step:?}");
    }
    c.start().await;
    // The round starts over a moment later, and takes 1.5 s at most to end.
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(port(&a).await, before);
    // The new one, which the endpoint did not know when it was bound, comes in by it.
    let path = relay.homes.path().join("photo");
    std::fs::write(&path, "photo").unwrap();
    let files = vec![FileSource::Path(path)];
    let id = c.send_files("a", files).await.unwrap();
    until(&c, &id, delivered).await;
    // Removed, it goes with the endpoint.
    let devices = a.destinations().into_iter();
    let gone = devices.filter(|d| d.name == "c").map(|d| d.id).next();
    a.remove_destination(&gone.unwrap()).await.unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_ne!(port(&a).await, before);
    a.stop().await;
    b.stop().await;
    c.stop().await;
}
