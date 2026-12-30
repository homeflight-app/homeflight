//! What a WebSocket that proves nothing costs the relay. Alone in its process, so that the resident size is
//! this test's.
#![cfg(target_os = "linux")] // It reads /proc/self.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::{config, start};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

fn rss_kib() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|l| l.starts_with("VmRSS:")).unwrap();
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

/// An open upgrade, with a frame of 60 KiB begun and not ended when `begun`.
async fn idle(addr: std::net::SocketAddr, path: &str, begun: bool) -> TcpStream {
    let mut s = TcpStream::connect(addr).await.unwrap();
    let head = format!(
        "GET {path} HTTP/1.1\r\nHost: relay.test\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\
         Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: AAAAAAAAAAAAAAAAAAAAAA==\r\n\
         Sec-WebSocket-Protocol: homeflight.v1\r\n\r\n"
    );
    s.write_all(head.as_bytes()).await.unwrap();
    let mut answer = [0; 12];
    s.read_exact(&mut answer).await.unwrap();
    assert_eq!(&answer, b"HTTP/1.1 101");
    if begun {
        let mut frame = vec![0u8; 55_000];
        frame[..4].copy_from_slice(&[0x82, 0xfe, 0xea, 0x60]);
        s.write_all(&frame).await.unwrap();
    }
    s
}

/// The most that `max_connections` of the deployment may take together, KiB: half of its container's.
const ROOM: u64 = 256 * 1024;

#[tokio::test]
async fn the_connections_of_the_deployment_fit_in_its_memory() {
    let deployed = std::fs::read_to_string("../deploy/hf-relay.toml").unwrap();
    let deployed: toml::Table = deployed.parse().unwrap();
    let most = deployed["limits"]["max_connections"].as_integer().unwrap();
    let most = u64::try_from(most).unwrap();
    let compose = std::fs::read_to_string("../deploy/compose.yaml").unwrap();
    let relay = compose.split("\n  hf-relay:\n").nth(1).unwrap();
    let limit = relay.split("mem_limit: ").nth(1).unwrap();
    let limit = limit.split('m').next().unwrap().parse::<u64>().unwrap();
    assert_eq!(limit * 1024, 2 * ROOM, "the test and compose.yaml disagree");

    let mut c = config();
    c.limits.connections_per_ip = 100_000;
    c.limits.ip_per_second = 100_000;
    c.limits.pair_invite_per_ip_hour = 100_000;
    let server = start(c).await;
    let count = 400;
    let mut costs = Vec::new();
    for begun in [false, true] {
        let before = rss_kib();
        let mut held = Vec::new();
        for i in 0..count {
            let invite = format!("/v1/pair/{i:0>21}A");
            let path = if i % 2 == 0 { "/v1/live" } else { &invite };
            held.push(idle(server.addr, path, begun).await);
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        costs.push((rss_kib() - before) / count);
        drop(held);
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    eprintln!(
        "KiB each: {} idle, {} with a frame begun",
        costs[0], costs[1]
    );
    assert!(costs[0] < 40, "{} KiB for nothing", costs[0]);
    let worst = costs[0].max(costs[1]) * most;
    assert!(worst <= ROOM, "{worst} KiB for {most} connections");
}
