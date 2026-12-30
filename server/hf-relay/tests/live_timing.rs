//! §8.4 rule 6: a ping every `ping_secs` (30) and a close after `idle_secs` (90) of silence, with the
//! timings shortened. The defaults are checked as values.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::time::{Duration, Instant};

use common::{Device, config, start};
use futures_util::StreamExt;
use hf_crypto::ids;
use hf_crypto::keys::{MailboxKey, Signer};
use hf_proto::relay::Registration;
use tokio_tungstenite::tungstenite::Message;

async fn registered(timing: (u64, u64)) -> (common::Server, Device) {
    let mut c = config();
    (c.timing.ping_secs, c.timing.idle_secs) = timing;
    let s = start(c.clone()).await;
    let mut d = Device::connect(&s, MailboxKey::from_seed(&[1; 32])).await;
    let solution = d.solve(&c);
    d.send_hello(d.hello(Some(Registration::Pow(solution))))
        .await;
    assert!(d.recv().await.is_some());
    (s, d)
}

#[test]
fn the_defaults_are_30_and_90_seconds() {
    let t = hf_relay::config::Timing::default();
    assert_eq!((t.ping_secs, t.idle_secs), (30, 90));
}

#[tokio::test]
async fn the_relay_pings_on_schedule_and_closes_a_connection_that_stays_silent() {
    let (s, mut d) = registered((1, 3)).await;
    let id = ids::mailbox_id(&d.mailbox.public());
    let started = Instant::now();
    // The client does not poll its socket, so it neither answers pings nor sends anything.
    tokio::time::sleep(Duration::from_millis(5500)).await;
    assert!(
        !s.state.is_live(&id),
        "closed after 3 s of silence, at the next ping"
    );
    // What it missed: pings, then the close.
    let mut pings = 0;
    while let Some(Ok(m)) = d.socket.next().await {
        pings += usize::from(matches!(m, Message::Ping(_)));
    }
    assert!(pings >= 2, "{pings} pings in {:?}", started.elapsed());
}

#[tokio::test]
async fn a_connection_that_answers_pings_stays_open() {
    let (s, mut d) = registered((1, 2)).await;
    let id = ids::mailbox_id(&d.mailbox.public());
    // Polling the socket answers each ping with a pong, which counts as a sign of life.
    let polling = async {
        while let Some(Ok(m)) = d.socket.next().await {
            assert!(matches!(m, Message::Ping(_)), "nothing but pings arrive");
        }
    };
    let ended = tokio::time::timeout(Duration::from_millis(5500), polling).await;
    assert!(ended.is_err(), "the connection was not closed");
    assert!(s.state.is_live(&id));
}
