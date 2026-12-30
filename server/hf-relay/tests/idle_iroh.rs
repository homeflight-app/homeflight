//! What a device connected by iroh's relay protocol costs the relay. Alone in its process, as `idle_memory`.
#![cfg(target_os = "linux")] // It reads /proc/self.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::{config, iroh};

fn rss_kib() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|l| l.starts_with("VmRSS:")).unwrap();
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

/// `idle_memory` holds every place to 256 MiB of the 512 of the container. With as much for each of these, and
/// the 64 MiB of `QUEUED_MAX` that wait for all of them, it still fits.
const ROOM: u64 = 256 * 1024;

#[tokio::test]
async fn as_many_connections_as_the_deployment_has_places_fit_in_its_memory() {
    let deployed = std::fs::read_to_string("../deploy/hf-relay.toml").unwrap();
    let deployed: toml::Table = deployed.parse().unwrap();
    let most = deployed["limits"]["max_connections"].as_integer().unwrap();
    let mut c = config();
    (c.limits.connections_per_ip, c.limits.ip_per_second) = (100_000, 100_000);
    c.limits.registrations_per_ip_hour = 100_000;
    let relay = iroh::start_iroh(c).await;
    let mut devices = Vec::new();
    for n in 0..100 {
        devices.push(iroh::connected(&relay, n).await);
    }
    let before = rss_kib();
    let mut held = Vec::new();
    for n in 0..200 {
        held.push(iroh::dial(&relay, n % 100).await.unwrap());
    }
    // The device's half too: it is in this process.
    let each = (rss_kib() - before) / 200;
    eprintln!("KiB each: {each}, both ends");
    let all = each * u64::try_from(most).unwrap();
    assert!(all <= ROOM, "{all} KiB for {most} connections");
}
