//! A slow consumer still receives every state-changing event.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::Duration;

use hf_crypto::keys::{MailboxKey, NodeKey};
use hf_proto::relay::{LiveToClient, PipeOffer};
use tokio::sync::mpsc;

use crate::config::{RelayConfig, RelayKeys};
use crate::core::Core;
use crate::live::{Backlog, Event, flush, intake};

#[tokio::test]
async fn a_slow_consumer_receives_every_pipe_offer() {
    let mut config = RelayConfig::new("http://127.0.0.1:1", "https://relay.test");
    config.dev = true;
    let keys = RelayKeys {
        mailbox: MailboxKey::from_seed(&[1; 32]),
        node: NodeKey::generate().unwrap(),
    };
    let core = Core::new(config, keys, None).unwrap();
    let (tx, mut rx) = mpsc::channel(4);
    let consumer = tokio::spawn(async move {
        let mut seen = Vec::new();
        while let Some(Event::PipeOffer(o)) = rx.recv().await {
            seen.push(o.n);
            if seen.len() % 100 == 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
        seen
    });
    let mut backlog = Backlog::new();
    for n in 0..1000 {
        let offer = PipeOffer {
            n,
            ..PipeOffer::default()
        };
        intake(&core, &tx, &mut backlog, LiveToClient::PipeOffer(offer)).unwrap();
        if backlog.len() > 4 {
            flush(&tx, &mut backlog).await;
        }
    }
    while !backlog.is_empty() {
        flush(&tx, &mut backlog).await;
    }
    drop(tx);
    let seen = consumer.await.unwrap();
    assert_eq!(seen, (0..1000).collect::<Vec<_>>());
}
