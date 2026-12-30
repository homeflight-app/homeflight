//! Two devices that dial each other at once, on a machine with several networks: iroh 1.7.0 leaves one of
//! the two connections with no path now and then (3 of 400), and what goes on it is not to be lost.

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::io::Cursor;
use std::sync::Arc;
use std::time::Duration;

use hf_proto::envelope::chunk::ObjectHeader;
use hf_transport_iroh::{Allow, Config, IrohTransport};
use iroh::SecretKey;
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};

async fn bind() -> IrohTransport {
    let mut config = Config::new(SecretKey::generate(), Allow(Arc::new(|_| true)));
    config.mdns = false;
    config.port_mapping = false;
    IrohTransport::bind(config).await.unwrap()
}

/// How many of the two could send nothing to the other a moment after both dialled.
async fn mute() -> usize {
    let (a, b) = (bind().await, bind().await);
    let (to_a, to_b) = (a.addr(), b.addr());
    // Not in the same instant: a little apart they cross just as well.
    let apart = Duration::from_millis(u64::from(a.id().as_bytes()[0]) % 40);
    let late = async {
        sleep(apart).await;
        b.connect(&to_a).await
    };
    let _ = tokio::join!(a.connect(&to_b), late);
    sleep(Duration::from_millis(2500)).await;
    let mut mute = 0;
    for (from, to) in [(&a, to_b), (&b, to_a)] {
        let header = ObjectHeader {
            transfer_id: [7; 16],
            length: 3,
            ..ObjectHeader::default()
        };
        let sent = from.send_object(to, &header, Cursor::new(b"abc"));
        let sent = timeout(Duration::from_secs(5), sent).await;
        mute += usize::from(!matches!(sent, Ok(Ok(_))));
    }
    a.close().await;
    b.close().await;
    mute
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "2 to 4 minutes; run it when iroh changes"]
async fn of_two_crossed_connections_none_goes_mute() {
    let (mut pairs, mut found) = (JoinSet::new(), 0);
    for _ in 0..1200 {
        if pairs.len() >= 16 {
            found += pairs.join_next().await.unwrap().unwrap();
        }
        pairs.spawn(mute());
    }
    while let Some(mute) = pairs.join_next().await {
        found += mute.unwrap();
    }
    assert_eq!(found, 0, "went mute");
}
