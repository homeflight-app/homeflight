//! A slow app never stalls the live connection: token updates, pings and close still go through, and
//! the offers it has not read wait in order.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::time::{Duration, Instant};

use common::*;
use hf_proto::common::Id16;
use hf_proto::relay::PipeOffer;
use hf_transport_relay::{Event, token_hash};

const TOKEN: [u8; 16] = [11; 16];
/// More than the app's event channel holds (see `client::EVENT_BACKLOG`).
const OFFERS: u64 = 300;

async fn wait_live(r: &Rig, target: &Id16) {
    for _ in 0..200 {
        if r.state.is_live(target) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("mailbox never became live");
}

async fn push_offers(r: &Rig, target: &Id16, count: u64) {
    let pushing = async {
        for n in 0..count {
            let offer = PipeOffer {
                n,
                ..PipeOffer::default()
            };
            while !r.state.offer(target, offer.clone()) {
                tokio::task::yield_now().await;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(5), pushing)
        .await
        .expect("offers reach the live connection");
}

#[tokio::test]
async fn a_slow_app_does_not_stall_the_live_connection() {
    let r = rig(|c| {
        c.timing.ping_secs = 1;
        c.timing.idle_secs = 2;
    })
    .await;
    let (c, mut events) = client(&r, 1).await;
    let target = mailbox_id(1);
    wait_live(&r, &target).await;
    push_offers(&r, &target, OFFERS).await;
    // The app reads nothing; the channel fills and offers wait in the backlog.
    tokio::time::sleep(Duration::from_millis(200)).await;

    let hash = token_hash(&TOKEN);
    c.register_tokens(&[hash], &[]);
    let mut registered = false;
    for _ in 0..100 {
        if r.state.token_live(&target, &hash) {
            registered = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(registered, "token update reaches the relay");

    // Longer than the relay's idle limit: an unanswered ping drops the connection.
    tokio::time::sleep(Duration::from_millis(3500)).await;

    let total = usize::try_from(OFFERS).unwrap();
    let mut seen = Vec::new();
    let mut connected = 0;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while seen.len() < total {
        let event = tokio::time::timeout_at(deadline, events.recv())
            .await
            .expect("events within 10 s")
            .expect("events channel open");
        match event {
            Event::Connected(_) => connected += 1,
            Event::Disconnected => panic!("connection dropped while the app was not reading"),
            Event::PipeOffer(o) => seen.push(o.n),
            _ => {}
        }
    }
    assert_eq!(connected, 1);
    assert_eq!(seen, (0..OFFERS).collect::<Vec<_>>());
    c.close().await;
}

#[tokio::test]
async fn close_returns_quickly_while_the_app_is_stuck() {
    let r = rig(|_| {}).await;
    let (c, _events) = client(&r, 1).await;
    let target = mailbox_id(1);
    wait_live(&r, &target).await;
    push_offers(&r, &target, OFFERS).await;
    tokio::time::sleep(Duration::from_millis(200)).await;

    let start = Instant::now();
    c.close().await;
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "close took {:?}",
        start.elapsed()
    );
}
