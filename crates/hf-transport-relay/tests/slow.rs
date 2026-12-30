//! An object that takes longer than the limit goes on while its bytes move, whichever side is the slow
//! one, and is given up once they stop.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[path = "slow/proxy.rs"]
mod proxy;

use std::io::Cursor;
use std::process::Command;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use common::*;
use hf_transport_relay::{ClientError, RelayClient, RelaySender, token_hash};
use proxy::{STOPPED, Speed, front, slow_proxy};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const TOKEN: [u8; 16] = [9; 16];
/// Seconds without a byte before a `PUT` is given up, in the child process: more than the kernel's buffers
/// take to empty.
const LIMIT: u64 = 16;
const SLOW: u64 = 512 * 1024;
/// It takes 32 s.
const SIZE: usize = 16 * 1024 * 1024;

/// Whether this is the process that runs the test `name`: the limit is set for a whole one.
fn in_child(name: &str) -> bool {
    let child = std::env::var_os("HF_TEST_SLOW_CHILD").is_some();
    if !child {
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture"])
            .env("HF_TEST_SLOW_CHILD", "1")
            .env("HF_TEST_STALL_SECS", LIMIT.to_string())
            .status();
        assert!(status.unwrap().success());
    }
    child
}

/// A sender and a connected receiver, each behind a proxy of its own.
async fn pair(r: &Rig) -> (RelaySender, Speed, RelayClient, Speed) {
    let behind = || {
        let (socket, addr) = front();
        (addr, slow_proxy(socket, r.addr))
    };
    let (addr, receiving) = behind();
    let (receiver, events) = RelayClient::connect(config(addr), keys(1)).await.unwrap();
    std::mem::forget(events); // keep the event channel open
    receiver.register_tokens(&[token_hash(&TOKEN)], &[]);
    let (addr, sending) = behind();
    let sender = RelaySender::new(config(addr)).unwrap();
    while sender
        .presence(&mailbox_id(1), &TOKEN)
        .await
        .unwrap()
        .is_none()
    {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    (sender, sending, receiver, receiving)
}

/// Moves one object and says how long the `PUT` took.
async fn moves(sender: &RelaySender, receiver: &RelayClient) -> Duration {
    let data = pattern(SIZE, 0);
    let (mailbox, body) = (mailbox_id(1), Cursor::new(data.clone()));
    let start = Instant::now();
    let put = async {
        let put = sender.send_object(&mailbox, &T, 1, &TOKEN, SIZE as u64, body);
        (put.await, start.elapsed())
    };
    let mut out = Vec::new();
    let ((put, took), got) = tokio::join!(put, receiver.recv_object(&T, 1, None, &mut out));
    assert!(put.is_ok(), "{put:?} after {took:?}");
    assert!(got.is_ok(), "{got:?}");
    assert!(out == data);
    took
}

#[tokio::test(flavor = "multi_thread")]
async fn an_object_from_a_slow_sender_arrives() {
    if !in_child("an_object_from_a_slow_sender_arrives") {
        return;
    }
    let r = rig(|c| c.timing.send_secs = 1).await;
    let (sender, sending, receiver, _) = pair(&r).await;
    sending.up.store(SLOW, Relaxed);
    let took = moves(&sender, &receiver).await;
    assert!(took > Duration::from_secs(LIMIT + 2), "only {took:?}");
}

#[tokio::test(flavor = "multi_thread")]
// The relay keeps a socket's unsent bytes few only where it runs (`hf_relay`'s `unsent.rs`): on Windows
// its send buffer takes a lot at once and then empties too slowly for this limit; with 20 s it arrives.
#[cfg_attr(windows, ignore = "the relay runs on Linux: this is about its socket")]
async fn an_object_to_a_slow_receiver_arrives() {
    if !in_child("an_object_to_a_slow_receiver_arrives") {
        return;
    }
    let r = rig(|c| c.timing.send_secs = 2).await;
    let (sender, _, receiver, receiving) = pair(&r).await;
    // Shorter than the kernel takes to empty a third of a full send buffer.
    receiving.down.store(SLOW, Relaxed);
    let took = moves(&sender, &receiver).await;
    assert!(took > Duration::from_secs(LIMIT + 2), "only {took:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_object_whose_bytes_stop_is_given_up() {
    if !in_child("an_object_whose_bytes_stop_is_given_up") {
        return;
    }
    let r = rig(|c| c.timing.send_secs = 60).await;
    let (sender, sending, receiver, _) = pair(&r).await;
    sending.up.store(SLOW, Relaxed);
    let stop = async {
        tokio::time::sleep(Duration::from_secs(LIMIT + 1)).await;
        sending.up.store(STOPPED, Relaxed);
        Instant::now()
    };
    let (mailbox, body) = (mailbox_id(1), Cursor::new(pattern(SIZE, 0)));
    let put = async {
        let put = sender.send_object(&mailbox, &T, 1, &TOKEN, SIZE as u64, body);
        (put.await, Instant::now())
    };
    let mut out = Vec::new();
    let both = async { tokio::join!(put, stop) };
    let ((put, ended), stopped) = tokio::select! {
        both = both => both,
        got = receiver.recv_object(&T, 1, None, &mut out) => panic!("{got:?}"),
    };
    assert_eq!(put, Err(ClientError::Transport));
    let after = ended.duration_since(stopped);
    assert!(after < Duration::from_secs(2 * LIMIT), "{after:?}");
}

/// The body is handed over at once and the answer comes after the limit, as from a relay whose receiver
/// is slow to take the last bytes.
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_later_than_the_limit_is_waited_for() {
    if !in_child("an_answer_later_than_the_limit_is_waited_for") {
        return;
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let data = pattern(1024, 0);
    let body = data.clone();
    let relay = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut got = Vec::new();
        while !got.ends_with(&body) {
            assert!(socket.read_buf(&mut got).await.unwrap() > 0);
        }
        tokio::time::sleep(Duration::from_secs(LIMIT + 2)).await;
        let answer = b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n";
        socket.write_all(answer).await.unwrap();
        socket
    });
    let sender = RelaySender::new(config(addr)).unwrap();
    let body = Cursor::new(data);
    let mailbox = mailbox_id(1);
    let put = sender.send_object(&mailbox, &T, 1, &TOKEN, 1024, body);
    assert_eq!(put.await, Ok(None));
    relay.await.unwrap();
}
