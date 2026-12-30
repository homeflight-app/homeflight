//! The pairs that move bytes at once are bounded, and so is the memory they take. One test, alone in its
//! process, so that the resident size is this one's.
#![cfg(target_os = "linux")] // It reads /proc/self.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "pipe_client/mod.rs"]
mod client;
mod common;

use std::net::SocketAddr;
use std::time::Duration;

use client::{Resp, Rig, Source, T, connected, owner, rig, send, target, token_header};
use hf_crypto::keys::MailboxKey;
use hf_proto::Error;
use hf_proto::relay::RelayError;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpSocket, TcpStream};
use tokio::task::JoinHandle;
use tokio::time::timeout;

const PLACES: usize = 24;
const SIZE: usize = 16 << 20;
/// The same zeros for all, so that the client costs nothing.
static ZEROS: [u8; 64 * 1024] = [0; 64 * 1024];
/// What the pairs of the deployment may take together, KiB: a quarter of its container's memory.
const ROOM: u64 = 128 * 1024;

fn rss_kib() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|l| l.starts_with("VmRSS:")).unwrap();
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

/// A `PUT` of `SIZE` bytes from 127.0.0.`from`, which sends as much of them as the relay takes.
async fn put(to: SocketAddr, from: u8, path: String) -> (u16, Vec<u8>) {
    let socket = TcpSocket::new_v4().unwrap();
    socket
        .bind(SocketAddr::from(([127, 0, 0, from], 0)))
        .unwrap();
    let mut s = socket.connect(to).await.unwrap();
    let (name, token) = token_header(1);
    let head = format!(
        "PUT {path} HTTP/1.1\r\nHost: relay.test\r\nConnection: close\r\n{name}: {token}\r\n\
         Content-Length: {SIZE}\r\n\r\n"
    );
    s.write_all(head.as_bytes()).await.unwrap();
    for _ in 0..SIZE / ZEROS.len() {
        if s.write_all(&ZEROS).await.is_err() {
            break;
        }
    }
    answer(s).await
}

/// The status and the body of the answer.
async fn answer(mut s: TcpStream) -> (u16, Vec<u8>) {
    let mut all = Vec::new();
    _ = s.read_to_end(&mut all).await;
    let end = all.windows(4).position(|w| w == b"\r\n\r\n");
    let status = all.get(9..12).and_then(|s| std::str::from_utf8(s).ok());
    let status = status.and_then(|s| s.parse().ok()).unwrap_or(0);
    (status, end.map_or(vec![], |e| all[e + 4..].to_vec()))
}

/// A pair whose `GET` came: it reads its head and nothing else.
async fn pair(r: &Rig, n: u64, from: u8) -> (JoinHandle<(u16, Vec<u8>)>, Resp) {
    let who = MailboxKey::from_seed(&[1; 32]);
    let path = target(&who, &T, n);
    let sending = tokio::spawn(put(r.server.addr, from, path.clone()));
    let headers = owner(r, &who, "GET", &path, &[]);
    let get = send(r.server.addr, "GET", &path, &headers, Source::Bytes(vec![])).await;
    (sending, get)
}

async fn busy(r: &Rig, n: u64, from: u8) {
    let (put, _get) = pair(r, n, from).await;
    let (status, body) = put.await.unwrap();
    assert_eq!(status, 429, "{n} from {from}");
    let code = RelayError::decode(&body).unwrap().code;
    assert_eq!(code, Error::RateLimited, "what a sender tries again");
}

fn deployed() -> u64 {
    let text = std::fs::read_to_string("../deploy/hf-relay.toml").unwrap();
    let table: toml::Table = text.parse().unwrap();
    let most = table["limits"]["max_pipes"].as_integer().unwrap();
    let compose = std::fs::read_to_string("../deploy/compose.yaml").unwrap();
    let relay = compose.split("\n  hf-relay:\n").nth(1).unwrap();
    let limit = relay.split("mem_limit: ").nth(1).unwrap();
    let limit = limit.split('m').next().unwrap().parse::<u64>().unwrap();
    assert_eq!(limit * 1024, 4 * ROOM, "the test and compose.yaml disagree");
    u64::try_from(most).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pairs_that_nobody_reads_fit_in_memory_and_give_their_places_back() {
    let r = rig(|c| {
        c.limits.max_pipes = PLACES;
        c.limits.pipe_wait_secs = 30;
        c.limits.free_quota = 1 << 40;
        c.timing.send_secs = 3;
    })
    .await;
    let mut dev = connected(&r, 1, &[1]).await;
    tokio::spawn(async move { while dev.recv().await.is_some() {} });
    let places = &r.server.state.pipe_places;

    let before = rss_kib();
    let mut held = Vec::new();
    let mut n = 0;
    for from in 1..=4 {
        for _ in 0..PLACES / 4 {
            n += 1;
            held.push(pair(&r, n, from).await);
        }
        if from == 1 {
            // Its share is taken, and the others still have theirs.
            busy(&r, 1000, 1).await;
        }
    }
    assert_eq!(places.available_permits(), 0);
    busy(&r, 1001, 9).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let each = (rss_kib() - before) / PLACES as u64;
    let most = deployed();
    eprintln!("{each} KiB for each pair, {} for {most}", each * most);
    assert!(each * most <= ROOM, "{each} KiB each, {most} pairs");

    // Nobody reads: each `PUT` ends, and what was on its way holds its place until the relay cuts the `GET`.
    let mut gets = Vec::new();
    for (put, get) in held {
        let ended = timeout(Duration::from_secs(10), put).await;
        assert_eq!(ended.expect("the PUT is still held").unwrap().0, 502);
        gets.push(get);
    }
    assert!(
        places.available_permits() < PLACES,
        "their bytes are still here"
    );
    timeout(Duration::from_secs(40), async {
        while places.available_permits() < PLACES {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("every place is free again");

    // The refused one goes through when it is tried again.
    let (put, get) = pair(&r, 1000, 1).await;
    assert_eq!(get.drain().await.0, SIZE as u64);
    assert_eq!(put.await.unwrap().0, 200);
}
