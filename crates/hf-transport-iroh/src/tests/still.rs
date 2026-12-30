//! A peer that is connected and reads nothing is given up; one that is only slow is not.

use std::io::Cursor;

use tokio::io::{AsyncReadExt, duplex};
use tokio::time::{Instant, sleep};

use super::*;
use crate::frame::{SentObject, write_object};
use crate::still::moving;

/// More than the peer's window takes unread.
const BIG: u64 = 4 << 20;
const STILL: Duration = Duration::from_secs(1);

async fn write(conn: &Connection, length: u64) -> Result<SentObject, Error> {
    let body = Cursor::new(vec![7; usize::try_from(length).unwrap()]);
    write_object(conn, &header(1, length), body, STILL).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_peer_that_is_there_and_does_not_read_is_given_up() {
    let harness = Harness::new().await;
    let conn = harness.connect().await;
    let sent = timeout(STILL * 5, write(&conn, BIG))
        .await
        .expect("waits for ever");
    assert!(matches!(sent, Err(Error::Timeout)), "{sent:?}");
    // The connection is not at fault: other things go on it.
    assert!(conn.close_reason().is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn no_free_stream_is_given_up_too() {
    let harness = Harness::new().await;
    let conn = harness.connect().await;
    let mut held = Vec::new();
    for n in 0..u64::from(MAX_STREAMS) {
        let mut send = conn.open_uni().await.unwrap();
        send.write_all(&header(n, 4).encode()).await.unwrap();
        held.push(send);
    }
    let sent = timeout(STILL * 5, write(&conn, 1));
    let sent = sent.await.expect("waits for ever");
    assert!(matches!(sent, Err(Error::Timeout)), "{sent:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_peer_that_reads_slowly_gets_it_all() {
    let harness = Harness::new().await;
    let conn = harness.connect().await;
    let taking = async {
        let object = harness.server.accept().await.unwrap();
        let (mut fast, mut slow) = duplex(64 * 1024);
        tokio::spawn(async move {
            let mut buf = vec![0; 64 * 1024];
            while slow.read(&mut buf).await.unwrap() > 0 {
                sleep(Duration::from_millis(60)).await;
            }
        });
        object.copy_to(&mut fast).await.unwrap()
    };
    let start = Instant::now();
    let (sent, taken) = tokio::join!(write(&conn, BIG), taking);
    sent.unwrap();
    assert_eq!(taken, BIG);
    assert!(start.elapsed() > STILL * 2, "{:?}", start.elapsed());
}

/// Nothing of this object moves, and the network is still at work on another one.
#[tokio::test(flavor = "multi_thread")]
async fn what_moves_slowly_on_the_connection_is_not_cut() {
    let harness = Harness::new().await;
    let conn = harness.connect().await;
    let mut other = conn.open_uni().await.unwrap();
    other.write_all(&header(1, BIG).encode()).await.unwrap();
    let step = async {
        for _ in 0..15 {
            sleep(STILL / 5).await;
            other.write_all(&[7]).await.unwrap();
        }
    };
    assert!(moving(&conn, STILL, step).await.is_ok());
    let quiet = moving(&conn, STILL, sleep(STILL * 5)).await;
    assert!(matches!(quiet, Err(Error::Timeout)));
}
