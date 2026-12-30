//! Requests whose client hangs up: nothing they left behind stays in RAM, and the table of
//! charged objects cannot be filled for free. Run with `--nocapture` for the measured figures.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "pipe_client/mod.rs"]
mod client;
mod common;

use std::time::Duration;

use client::{
    Rig, Source, T, connected, mailbox_hex, now, owner, put_headers, rig, send, target,
    token_header,
};
use common::Device;
use hf_crypto::keys::{MailboxKey, Signer};
use hf_proto::relay::{LiveToClient, hex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::task::JoinHandle;

const ROUNDS: u64 = 20;
const BATCH: u64 = 100;

/// Waits until `f` holds, for at most five seconds.
async fn until(f: impl Fn() -> bool) -> bool {
    for _ in 0..1000 {
        if f() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    f()
}

/// Reads and drops everything the relay sends the device, so that its connection never backs up.
fn drain(mut d: Device) -> JoinHandle<()> {
    tokio::spawn(async move { while d.recv().await.is_some() {} })
}

fn spawn_request(
    r: &Rig,
    method: &'static str,
    t: String,
    h: Vec<(String, String)>,
) -> JoinHandle<()> {
    let addr = r.server.addr;
    let body = if method == "PUT" { vec![3; 10] } else { vec![] };
    tokio::spawn(async move {
        send(addr, method, &t, &h, Source::Bytes(body)).await;
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_thousand_abandoned_queries_leave_nothing_waiting() {
    let r = rig(|c| c.timing.query_secs = 600).await;
    let mut d = connected(&r, 1, &[1, 2]).await;
    let who = MailboxKey::from_seed(&[1; 32]);
    let queries = &r.server.state.queries;
    let mut peak = 0;
    for _ in 0..500 {
        let asks: Vec<JoinHandle<()>> = [1u8, 1, 2, 2]
            .map(|t| {
                let target = format!("/v1/card/{}?for={}", mailbox_hex(&who), hex(&[0xd1; 16]));
                spawn_request(&r, "GET", target, vec![token_header(t)])
            })
            .into();
        for _ in 0..4 {
            let frame = tokio::time::timeout(Duration::from_secs(3), d.recv()).await;
            assert!(
                matches!(frame, Ok(Some(LiveToClient::Query(_)))),
                "{frame:?}"
            );
        }
        peak = peak.max(queries.len());
        for a in asks {
            a.abort();
        }
        assert!(
            until(|| queries.is_empty()).await,
            "left: {}",
            queries.len()
        );
    }
    eprintln!(
        "2000 queries abandoned, peak {peak} waiting, {} left",
        queries.len()
    );
    assert_eq!((peak, queries.len()), (4, 0));
}

/// Abandons `ROUNDS * BATCH` requests that each leave a waiter in the hub; returns the peak.
async fn abandon(r: &Rig, who: &MailboxKey, method: &'static str) -> usize {
    let hub = &r.server.state.hub;
    let mut peak = 0;
    for round in 0..ROUNDS {
        let waiting: Vec<JoinHandle<()>> = (0..BATCH)
            .map(|i| {
                let t = target(who, &T, round * BATCH + i);
                let h = if method == "PUT" {
                    put_headers(1, &[])
                } else {
                    owner(r, who, "GET", &t, &[])
                };
                spawn_request(r, method, t, h)
            })
            .collect();
        let full = usize::try_from(BATCH).unwrap();
        assert!(until(|| hub.len() == full).await, "{} waiting", hub.len());
        peak = peak.max(hub.len());
        for w in waiting {
            w.abort();
        }
        assert!(until(|| hub.is_empty()).await, "left: {}", hub.len());
    }
    peak
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_thousand_abandoned_puts_and_gets_leave_the_hub_empty() {
    let r = rig(|c| c.limits.pipe_wait_secs = 600).await;
    let _drain = drain(connected(&r, 1, &[1]).await);
    let who = MailboxKey::from_seed(&[1; 32]);
    let puts = abandon(&r, &who, "PUT").await;
    let gets = abandon(&r, &who, "GET").await;
    let hub = &r.server.state.hub;
    eprintln!(
        "{} PUTs and {} GETs abandoned, peak {puts} and {gets} waiting, {} left; {} objects charged",
        ROUNDS * BATCH,
        ROUNDS * BATCH,
        hub.len(),
        r.server.state.quota.charged(now(&r))
    );
    assert_eq!((hub.len(), r.server.state.quota.charged(now(&r))), (0, 0));
}

/// One object moved to a connected receiver; the status of the `PUT`.
async fn transfer(r: &Rig, who: &MailboxKey, n: u64, size: usize) -> u16 {
    let (addr, t) = (r.server.addr, target(who, &T, n));
    let headers = put_headers(1, &[]);
    let put = tokio::spawn(async move {
        send(addr, "PUT", &t, &headers, Source::Bytes(vec![3; size]))
            .await
            .status
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    let t = target(who, &T, n);
    let headers = owner(r, who, "GET", &t, &[]);
    send(addr, "GET", &t, &headers, Source::Bytes(vec![]))
        .await
        .body()
        .await;
    put.await.unwrap()
}

#[tokio::test]
async fn empty_puts_are_never_remembered_and_a_full_charged_table_never_refuses() {
    let r = rig(|c| c.limits.max_tracked = 40).await;
    let _a = drain(connected(&r, 1, &[1]).await);
    let _b = drain(connected(&r, 2, &[1]).await);
    let (own, other) = (
        MailboxKey::from_seed(&[1; 32]),
        MailboxKey::from_seed(&[2; 32]),
    );
    // The attack: 40 zero-length PUTs to the sender's own mailbox; they wait and time out.
    let empty: Vec<JoinHandle<u16>> = (0..40)
        .map(|n| {
            let (addr, t, h) = (r.server.addr, target(&own, &T, n), put_headers(1, &[]));
            tokio::spawn(async move {
                send(addr, "PUT", &t, &h, Source::Bytes(vec![]))
                    .await
                    .status
            })
        })
        .collect();
    for e in empty {
        assert_eq!(e.await.unwrap(), 409);
    }
    assert_eq!(
        r.server.state.quota.charged(now(&r)),
        0,
        "an empty object is not remembered"
    );
    // Objects that move bytes: one prefix holds at most 40 / 16 = 2 entries, and the table never refuses.
    for n in 100..110 {
        assert_eq!(transfer(&r, &other, n, 10).await, 200, "object {n}");
    }
    let held = r.server.state.quota.charged(now(&r));
    eprintln!("10 objects moved from one prefix with max_tracked = 40: {held} remembered");
    assert_eq!(held, 2);
    let left = |r: &Rig| {
        let s = &r.server.state;
        s.quota
            .status(
                &hf_relay::quota::Payer::free(hf_crypto::ids::mailbox_id(&other.public())),
                now(r),
            )
            .left
    };
    let before = left(&r);
    assert_eq!(transfer(&r, &other, 109, 10).await, 200);
    assert_eq!(
        left(&r),
        before,
        "a repeat of a remembered object is not charged again"
    );
}

/// A `PUT` of 1000 bytes that sends 500 and then nothing.
async fn silent_put(r: &Rig, who: &MailboxKey) -> TcpStream {
    let (name, value) = token_header(1);
    let head = format!(
        "PUT {} HTTP/1.1\r\nHost: relay.test\r\n{name}: {value}\r\nContent-Length: 1000\r\n\r\n",
        target(who, &T, 1)
    );
    let mut s = TcpStream::connect(r.server.addr).await.unwrap();
    s.write_all(head.as_bytes()).await.unwrap();
    s.write_all(&[3; 500]).await.unwrap();
    s
}

/// The status of the answer on `s`, once the relay has closed the connection.
async fn answer_and_close(mut s: TcpStream) -> String {
    let mut out = Vec::new();
    let read = tokio::time::timeout(Duration::from_secs(5), s.read_to_end(&mut out)).await;
    assert!(read.is_ok(), "the connection is still open");
    let line = String::from_utf8_lossy(&out);
    line.split(' ').nth(1).unwrap_or_default().to_owned()
}

#[tokio::test]
async fn a_sender_that_goes_silent_ends_the_pipe() {
    let r = rig(|c| c.timing.send_secs = 1).await;
    let _drain = drain(connected(&r, 1, &[1]).await);
    let who = MailboxKey::from_seed(&[1; 32]);
    let put = silent_put(&r, &who).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let t = target(&who, &T, 1);
    let h = owner(&r, &who, "GET", &t, &[]);
    let get = send(r.server.addr, "GET", &t, &h, Source::Bytes(vec![])).await;
    assert_eq!(answer_and_close(put).await, "400");
    let cut = tokio::time::timeout(Duration::from_secs(5), get.drain()).await;
    assert_eq!(cut.expect("the GET is cut").0, 500);
}

#[tokio::test]
async fn a_get_that_leaves_ends_the_put_of_a_silent_sender() {
    let r = rig(|c| c.timing.send_secs = 600).await;
    let _drain = drain(connected(&r, 1, &[1]).await);
    let who = MailboxKey::from_seed(&[1; 32]);
    let put = silent_put(&r, &who).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let t = target(&who, &T, 1);
    let h = owner(&r, &who, "GET", &t, &[]);
    let get = send(r.server.addr, "GET", &t, &h, Source::Bytes(vec![])).await;
    drop(get);
    assert_eq!(answer_and_close(put).await, "502");
}

#[tokio::test]
async fn a_get_that_stops_reading_ends_the_put() {
    let r = rig(|c| {
        c.timing.send_secs = 1;
        c.dev = true;
        c.limits.pipe_object_max = 64 << 20;
    })
    .await;
    let _drain = drain(connected(&r, 1, &[1]).await);
    let who = MailboxKey::from_seed(&[1; 32]);
    let (addr, t, h) = (r.server.addr, target(&who, &T, 1), put_headers(1, &[]));
    let put = tokio::spawn(async move {
        send(addr, "PUT", &t, &h, Source::Pattern(64 << 20))
            .await
            .status
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    let t = target(&who, &T, 1);
    let h = owner(&r, &who, "GET", &t, &[]);
    let _unread = send(addr, "GET", &t, &h, Source::Bytes(vec![])).await;
    let status = tokio::time::timeout(Duration::from_secs(8), put).await;
    assert_eq!(status.expect("the PUT is still held").unwrap(), 502);
}
