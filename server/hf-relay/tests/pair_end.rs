//! How the relay leaves a pairing channel: with nothing unread, and soon.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::time::Duration;

use common::{Server, config, start};
use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpStream;
use tokio::time::{Instant, sleep, timeout};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

async fn join(s: &Server) -> Ws {
    let url = format!("ws://{}/v1/pair/AAAAAAAAAAAAAAAAAAAAAA", s.addr);
    tokio_tungstenite::connect_async(url).await.unwrap().0
}

/// Two that are in the channel and have heard so.
async fn paired(s: &Server) -> (Ws, Ws) {
    let (mut a, mut b) = (join(s).await, join(s).await);
    a.next().await.unwrap().unwrap();
    b.next().await.unwrap().unwrap();
    (a, b)
}

fn some(n: usize) -> Message {
    Message::Binary(vec![1; n].into())
}

/// The peer declines and closes while this side is still sending. A reset would lose, on Windows, what
/// this side had not read.
#[tokio::test]
async fn one_that_sends_while_the_peer_leaves_is_not_reset() {
    let s = start(config()).await;
    let (mut a, mut b) = paired(&s).await;
    b.send(some(40)).await.unwrap();
    b.close(None).await.unwrap();
    // Read late: by then the relay has said that the peer left.
    for _ in 0..5 {
        a.send(some(40)).await.expect("the relay is gone");
        sleep(Duration::from_millis(50)).await;
    }
    let mut got = Vec::new();
    while let Some(next) = timeout(Duration::from_secs(5), a.next()).await.unwrap() {
        got.push(next.expect("a reset"));
    }
    assert!(matches!(
        got[..],
        [Message::Binary(_), Message::Binary(_), Message::Close(_)]
    ));
}

/// Waits until all the places are free but `held`.
async fn freed(s: &Server, held: usize) -> Duration {
    let from = Instant::now();
    let all = s.state.config.limits.max_connections;
    while s.state.connections.available_permits() < all - held {
        assert!(from.elapsed() < Duration::from_secs(5), "still held");
        sleep(Duration::from_millis(10)).await;
    }
    from.elapsed()
}

#[tokio::test]
async fn one_that_never_leaves_keeps_its_place_a_second_at_most() {
    let s = start(config()).await;
    let (a, b) = paired(&s).await;
    // A third is told that the channel is taken, and does not answer.
    let _silent = join(&s).await;
    let took = freed(&s, 2).await;
    assert!(took < Duration::from_millis(1500), "{took:?}");
    // Nor does one that goes on sending gain time.
    let mut noisy = join(&s).await;
    let sending = tokio::spawn(async move { while noisy.send(some(60_000)).await.is_ok() {} });
    let took = freed(&s, 2).await;
    assert!(took < Duration::from_millis(1500), "{took:?}");
    sending.await.unwrap();
    drop((a, b));
}
