//! An offered object whose sender left, and a client that others still hold after its time.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::io::Cursor;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Duration;

use common::{Rig, T, client, config, keys, mailbox_id, rig, wait_for};
use hf_proto::Error;
use hf_transport_relay::{ConnectionState, Event, RelayClient, token_hash};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep, timeout};

const TOKEN: [u8; 16] = [9; 16];

/// A relay where a `GET` with no `PUT` waits for as long as in production.
async fn patient() -> Rig {
    rig(|c| c.limits.pipe_wait_secs = 50).await
}

/// Forwards to `target`; what the relay says takes `delay` milliseconds more to arrive.
async fn far(target: SocketAddr, delay: Arc<AtomicU64>) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((from, _)) = listener.accept().await {
            let to = TcpStream::connect(target).await.unwrap();
            let ((mut up_in, mut down_out), (mut down_in, mut up_out)) =
                (from.into_split(), to.into_split());
            tokio::spawn(async move { tokio::io::copy(&mut up_in, &mut up_out).await });
            let delay = delay.clone();
            tokio::spawn(async move {
                let mut buf = vec![0; 65536];
                while let Ok(n @ 1..) = down_in.read(&mut buf).await {
                    sleep(Duration::from_millis(delay.load(Relaxed))).await;
                    if down_out.write_all(&buf[..n]).await.is_err() {
                        break;
                    }
                }
            });
        }
    });
    addr
}

/// Offers `receiver` an object of one byte that stays at the relay until the task ends.
async fn offered(
    r: &Rig,
    receiver: &RelayClient,
    events: &mut mpsc::Receiver<Event>,
) -> tokio::task::JoinHandle<bool> {
    receiver.register_tokens(&[token_hash(&TOKEN)], &[]);
    let (sender, _) = client(r, 2).await;
    while !matches!(sender.presence(&mailbox_id(1), &TOKEN).await, Ok(Some(_))) {
        sleep(Duration::from_millis(20)).await;
    }
    let put = tokio::spawn(async move {
        let mailbox = mailbox_id(1);
        let put = sender.send_object(&mailbox, &T, 1, &TOKEN, 1, Cursor::new(vec![7]));
        put.await.is_ok()
    });
    wait_for(events, |e| matches!(e, Event::PipeOffer(_))).await;
    put
}

#[tokio::test]
async fn an_offered_object_whose_sender_left_is_given_up_soon() {
    let r = patient().await;
    let (receiver, mut events) = client(&r, 1).await;
    let put = offered(&r, &receiver, &mut events).await;
    put.abort();
    let _ = put.await;
    while !r.state.hub.is_empty() {
        sleep(Duration::from_millis(10)).await;
    }
    let mut out = Vec::new();
    let got = timeout(
        Duration::from_secs(15),
        receiver.recv_object(&T, 1, None, &mut out),
    );
    let error = got.await.expect("it waits for nobody").unwrap_err();
    assert_eq!(error.code(), Some(Error::NotFound));
    assert!(out.is_empty());
    // The next `PUT` of the same object is offered and not given to the `GET` that left.
    let put = offered(&r, &receiver, &mut events).await;
    receiver.recv_object(&T, 1, None, &mut out).await.unwrap();
    assert!(put.await.unwrap());
    assert_eq!(out, [7]);
}

/// Each answer takes longer than the wait for one: the object is there, and is not given up.
#[tokio::test]
async fn an_offered_object_is_waited_for_on_a_very_slow_network() {
    let r = patient().await;
    let delay = Arc::new(AtomicU64::new(0));
    let addr = far(r.addr, delay.clone()).await;
    let connected = RelayClient::connect(config(addr), keys(1)).await;
    let (receiver, mut events) = connected.unwrap();
    let put = offered(&r, &receiver, &mut events).await;
    delay.store(8000, Relaxed);
    let mut out = Vec::new();
    let start = Instant::now();
    receiver.recv_object(&T, 1, None, &mut out).await.unwrap();
    assert!(start.elapsed() > Duration::from_secs(7));
    assert!(put.await.unwrap());
    assert_eq!(out, [7]);
}

/// Asked for by its token and not for an offer: the sender may come later.
#[tokio::test]
async fn an_object_that_was_not_offered_is_waited_for() {
    let r = patient().await;
    let (receiver, _events) = client(&r, 1).await;
    let (sender, _) = client(&r, 2).await;
    let put = async {
        sleep(Duration::from_secs(8)).await;
        let mailbox = mailbox_id(1);
        let put = sender.send_object(&mailbox, &T, 1, &TOKEN, 1, Cursor::new(vec![7]));
        put.await
    };
    let mut out = Vec::new();
    let hash = Some(token_hash(&TOKEN));
    let (put, got) = tokio::join!(put, receiver.recv_object(&T, 1, hash, &mut out));
    put.unwrap();
    got.unwrap();
}

/// A send that goes on holds the client of the round before.
#[tokio::test]
async fn a_client_that_left_does_not_take_the_mailbox_back() {
    let r = patient().await;
    let (before, _old) = client(&r, 1).await;
    before.leave();
    let (_after, mut events) = client(&r, 1).await;
    wait_for(&mut events, |e| matches!(e, Event::Connected(_))).await;
    let taken = async { while !matches!(events.recv().await, Some(Event::Disconnected)) {} };
    let taken = timeout(Duration::from_secs(2), taken).await;
    assert!(taken.is_err(), "the mailbox was taken back");
    assert_eq!(*before.connection().borrow(), ConnectionState::Down);
}
