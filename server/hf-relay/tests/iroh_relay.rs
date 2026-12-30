//! iroh's relay protocol (`routes::iroh`): whom it serves, who pays for what it carries, and what goes on once
//! the day's limit is spent.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use common::iroh::{connected, dial, seed, start_iroh as start};
use common::{Device, START, Server, config};
use futures_util::{SinkExt, StreamExt};
use hf_crypto::ids::mailbox_id;
use hf_crypto::keys::{MailboxKey, NodeKey, Signer};
use hf_proto::Error;
use hf_proto::common::Id16;
use hf_proto::relay::Registration;
use hf_relay::quota::Payer;
use iroh::SecretKey;
use iroh_relay::client::Client;
use iroh_relay::protos::relay::{ClientToRelayMsg, Datagrams, RelayToClientMsg};

const DAY: u64 = 24 * 3600;
/// What a datagram of 10 000 bytes costs: its type, its receiver and its mark go with it.
const COST: u64 = 10_034;

fn mailbox(d: &Device) -> Id16 {
    mailbox_id(&d.mailbox.public())
}

/// Ends the live connection of `d` and waits for the relay to see it.
async fn leave(s: &Server, mut d: Device) {
    let id = mailbox(&d);
    d.socket.close(None).await.unwrap();
    while s.state.is_live(&id) {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // The node id leaves with the same task, right after the mailbox.
    tokio::time::sleep(Duration::from_millis(100)).await;
}

async fn send(from: &mut Client, to: u8, len: usize) {
    let message = ClientToRelayMsg::Datagrams {
        dst_endpoint_id: SecretKey::from_bytes(&seed(to)).public(),
        datagrams: Datagrams::from(vec![7; len]),
    };
    from.send(message).await.unwrap();
}

/// The bytes of the next datagram, `None` when none comes in half a second.
async fn next(client: &mut Client) -> Option<usize> {
    let datagram = async {
        loop {
            if let RelayToClientMsg::Datagrams { datagrams, .. } = client.next().await?.unwrap() {
                return Some(datagrams.contents.len());
            }
        }
    };
    let next = tokio::time::timeout(Duration::from_millis(500), datagram).await;
    next.ok().flatten()
}

fn used(s: &Server, mailbox: Id16) -> u64 {
    let now = s.state.clock.now();
    let left = s.state.quota.status(&Payer::free(mailbox), now).left;
    s.state.config.limits.free_quota - left
}

/// A relay with this daily limit, `1` and `2` connected to it both ways, and the mailbox of `2`.
async fn two(free_quota: u64) -> (Server, [Device; 2], Client, Client) {
    let mut c = config();
    c.limits.free_quota = free_quota;
    let s = start(c).await;
    let devices = [connected(&s, 1).await, connected(&s, 2).await];
    let (a, b) = (dial(&s, 1).await.unwrap(), dial(&s, 2).await.unwrap());
    (s, devices, a, b)
}

#[tokio::test]
async fn a_connected_device_is_served_at_once_and_an_unknown_one_refused_after_the_wait() {
    let s = start(config()).await;
    let _d = connected(&s, 1).await;
    let began = Instant::now();
    assert!(dial(&s, 1).await.is_some());
    assert!(began.elapsed() < Duration::from_secs(1));
    assert!(dial(&s, 2).await.is_none());
    let waited = began.elapsed();
    assert!(waited >= Duration::from_secs(2), "{waited:?}");
    assert!(waited < Duration::from_secs(6), "{waited:?}");
}

#[tokio::test]
async fn a_device_whose_hello_comes_during_the_wait_is_served() {
    let s = start(config()).await;
    let hello = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        // Another device entering does not end the wait.
        let other = connected(&s, 2).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        (other, connected(&s, 1).await)
    };
    let (client, _devices) = tokio::join!(dial(&s, 1), hello);
    assert!(client.is_some());
}

#[tokio::test]
async fn a_device_is_served_for_ten_minutes_after_its_last_connection() {
    let s = start(config()).await;
    let (first, second) = (connected(&s, 1).await, connected(&s, 1).await);
    leave(&s, first).await;
    s.time.store(START + 5000, Ordering::Relaxed);
    s.state.sweep();
    assert!(dial(&s, 1).await.is_some(), "one connection is left");
    leave(&s, second).await;
    s.time.store(START + 5599, Ordering::Relaxed);
    s.state.sweep();
    assert!(dial(&s, 1).await.is_some());
    tokio::time::sleep(Duration::from_millis(300)).await;
    s.time.store(START + 5600, Ordering::Relaxed);
    assert!(dial(&s, 1).await.is_none());
}

#[tokio::test]
async fn a_full_table_forgets_the_one_gone_for_longest_and_never_a_connected_one() {
    let mut c = config();
    c.limits.max_tracked = 2;
    let s = start(c).await;
    let _stays = connected(&s, 1).await;
    let gone = connected(&s, 2).await;
    leave(&s, gone).await;
    // `max_tracked` also bounds the used challenges: these expire, the node id does not yet.
    s.time.store(START + 301, Ordering::Relaxed);
    let _new = connected(&s, 3).await;
    assert!(dial(&s, 1).await.is_some());
    assert!(dial(&s, 3).await.is_some());
    assert!(dial(&s, 2).await.is_none());
}

#[tokio::test]
async fn a_hello_with_a_bad_node_proof_never_enters() {
    let s = start(config()).await;
    let mut d = Device::connect(&s, MailboxKey::generate().unwrap()).await;
    d.node = NodeKey::from_seed(&seed(1));
    let mut hello = d.hello(Some(Registration::Pow(d.solve(&s.state.config))));
    let other = NodeKey::generate().unwrap();
    let origin = &s.state.config.origin;
    hello.node_sig = other.sign_live_hello_proof(&d.challenge.nonce, origin, &d.mailbox.public());
    d.send_hello(hello).await;
    assert_eq!(d.expect_error().await, Error::AuthFailed);
    assert!(dial(&s, 1).await.is_none());
}

#[tokio::test]
async fn what_it_carries_spends_the_receivers_limit_the_same_as_the_pipes() {
    let (s, [a_device, b_device], mut a, mut b) = Box::pin(two(1_000_000)).await;
    for _ in 0..3 {
        send(&mut a, 2, 10_000).await;
        assert_eq!(next(&mut b).await, Some(10_000));
    }
    assert_eq!(used(&s, mailbox(&b_device)), 3 * COST);
    assert_eq!(
        used(&s, mailbox(&a_device)),
        0,
        "nothing of what it may receive"
    );
    // The pipe goes on from there.
    let payer = Payer::free(mailbox(&b_device));
    let now = s.state.clock.now();
    let object = ([1; 16], 0, 1_000_000 - 3 * COST);
    let status = s.state.quota.charge(&payer, object, [0; 16], now);
    assert_eq!(status.unwrap().left, 0);
    let line = s.state.counters.take_line();
    assert!(line.contains(&format!("pipe_bytes={}", 3 * COST)), "{line}");
}

#[tokio::test]
async fn a_device_that_left_is_still_charged_to_its_mailbox_while_iroh_keeps_it_connected() {
    let (s, [_a_device, b_device], mut a, mut b) = Box::pin(two(1_000_000)).await;
    let id = mailbox(&b_device);
    leave(&s, b_device).await;
    s.time.store(START + 5000, Ordering::Relaxed);
    s.state.sweep();
    send(&mut a, 2, 10_000).await;
    assert_eq!(next(&mut b).await, Some(10_000));
    assert_eq!(used(&s, id), COST);
}

#[tokio::test]
async fn the_devices_of_one_address_share_its_limit_too() {
    // An IPv4 address has ten times the limit of a mailbox.
    let (s, _devices, mut a, mut b) = Box::pin(two(200_000)).await;
    let now = s.state.clock.now();
    let ip = s.addr.ip();
    let tag = s.state.limits.ip_tag(ip, now).unwrap();
    for n in 0..10 {
        let other = Payer::free([n; 16]).with_ip(ip, tag);
        let object = ([n; 16], 0, 200_000);
        s.state.quota.charge(&other, object, tag, now).unwrap();
    }
    // What is left is the tenth that lets devices find each other.
    let mut got = 0;
    for _ in 0..15 {
        send(&mut a, 2, 10_000).await;
        got += next(&mut b).await.map_or(0, |_| 1);
    }
    assert_eq!(got, 128 * 1024 / COST);
}

#[tokio::test]
async fn over_the_limit_only_enough_to_find_each_other_goes_and_then_nothing_for_a_while() {
    let (s, [_a, b_device], mut a, mut b) = Box::pin(two(2_000_000)).await;
    let payer = Payer::free(mailbox(&b_device));
    let all = ([1; 16], 0, 2_000_000);
    s.state.quota.charge(&payer, all, [0; 16], START).unwrap();
    let burst = 128 * 1024 / COST;
    let mut total = 0;
    for round in 0..3 {
        let now = START + round * 90;
        s.time.store(now, Ordering::Relaxed);
        let mut got = 0;
        for _ in 0..burst + 3 {
            send(&mut a, 2, 10_000).await;
            got += next(&mut b).await.map_or(0, |_| 1);
        }
        if round == 0 {
            assert_eq!(got, burst);
            // Longer than the 30 s after which iroh gives a silent way up, whatever is sent meanwhile.
            s.time.store(now + 89, Ordering::Relaxed);
            send(&mut a, 2, 100).await;
            assert_eq!(next(&mut b).await, None);
        }
        total += got;
    }
    assert!(
        total * COST <= 200_000,
        "a tenth of the limit a day: {total}"
    );
    assert!(total * COST > 180_000, "{total}");
    s.time.store((START / DAY + 1) * DAY, Ordering::Relaxed);
    send(&mut a, 2, 10_000).await;
    assert_eq!(next(&mut b).await, Some(10_000), "another day");
}

#[tokio::test]
async fn who_sends_pays_too_ten_times_a_limit_and_then_only_enough_to_find_each_other() {
    let (s, [a_device, b_device], mut a, mut b) = Box::pin(two(200_000)).await;
    let _others = [connected(&s, 3).await, connected(&s, 4).await];
    let mut third = dial(&s, 3).await.unwrap();
    let mut fourth = dial(&s, 4).await.unwrap();
    // What it has sent today to others.
    let now = s.state.clock.now();
    let sender = Payer::free([9; 16]).with_sender(mailbox(&a_device));
    for n in 0..9 {
        let one = Payer::free([n; 16]).with_sender(mailbox(&a_device));
        assert!(s.state.quota.carry(&one, 200_000, now));
    }
    // A tenth one is still served whole.
    for _ in 0..19 {
        send(&mut a, 2, 10_000).await;
        assert_eq!(next(&mut b).await, Some(10_000));
    }
    assert_eq!(s.state.quota.status(&sender, now).left, 200_000 - 19 * COST);
    send(&mut a, 3, 9_000).await;
    assert_eq!(next(&mut third).await, Some(9_000));
    let before = used(&s, mailbox(&b_device));
    let mut got = 0;
    for _ in 0..15 {
        send(&mut a, 3, 10_000).await;
        got += next(&mut third).await.map_or(0, |_| 1);
    }
    assert_eq!(got, 128 * 1024 / COST);
    // It took nothing from who it did not send to, nor from the bursts of its receiver.
    assert_eq!(used(&s, mailbox(&b_device)), before);
    send(&mut fourth, 3, 10_000).await;
    assert_eq!(next(&mut third).await, Some(10_000));
}

#[tokio::test]
async fn a_node_id_has_two_connections_at_most() {
    let s = start(config()).await;
    let _device = connected(&s, 1).await;
    let first = dial(&s, 1).await.unwrap();
    // One that changed network, whose old connection the relay has not yet seen end.
    let _second = dial(&s, 1).await.unwrap();
    assert!(dial(&s, 1).await.is_none());
    drop(first);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(dial(&s, 1).await.is_some());
}

#[tokio::test]
async fn a_device_sends_no_faster_than_the_pipe_lets_it() {
    let mut c = config();
    c.limits.pipe_bytes_per_second = 1_000_000;
    let s = start(c).await;
    let _devices = [connected(&s, 1).await, connected(&s, 2).await];
    let (mut a, mut b) = (dial(&s, 1).await.unwrap(), dial(&s, 2).await.unwrap());
    let began = Instant::now();
    let sending = async {
        for _ in 0..40 {
            send(&mut a, 2, 50_000).await;
        }
    };
    let receiving = async {
        for n in 0..40 {
            assert_eq!(next(&mut b).await, Some(50_000), "{n}");
        }
    };
    tokio::join!(sending, receiving);
    let took = began.elapsed();
    assert!(took > Duration::from_millis(1700), "{took:?}");
    assert!(took < Duration::from_secs(4), "{took:?}");
}

#[tokio::test]
async fn it_says_that_it_is_there_and_serves_nobody_when_none_is_announced() {
    let status = async |s: &Server, path: &str| {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut socket = tokio::net::TcpStream::connect(s.addr).await.unwrap();
        let request = format!("GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n");
        socket.write_all(request.as_bytes()).await.unwrap();
        let mut answer = String::new();
        socket.read_to_string(&mut answer).await.unwrap();
        answer[9..12].to_owned()
    };
    let s = start(config()).await;
    assert_eq!(status(&s, "/ping").await, "200");
    assert_eq!(status(&s, "/generate_204").await, "204");
    let without = common::start(config()).await;
    let _d = connected(&without, 1).await;
    assert!(dial(&without, 1).await.is_none());
}
