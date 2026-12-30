//! Memory under a flood of watches and of pairing channels. Alone in its process so the resident size is
//! this test's.
#![cfg(target_os = "linux")] // It reads /proc/self.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{config, start};
use futures_util::{SinkExt, StreamExt};
use hf_relay::watches::{NewWatch, Watches};
use tokio_tungstenite::tungstenite::Message;

fn rss_kib() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|l| l.starts_with("VmRSS:")).unwrap();
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

fn watch_flood() {
    let cap = 16_384;
    let table = Watches::new(cap);
    let before = rss_kib();
    let mut refused = 0usize;
    for i in 0..100_000u32 {
        let token = hf_proto::push::WakeToken {
            key_id: 1,
            expires: common::START + 1000,
            sealed: vec![(i % 251) as u8; 2000],
            ..Default::default()
        };
        let digest = *blake3::hash(&i.to_be_bytes()).as_bytes();
        let mut ip = [0u8; 16];
        ip[..4].copy_from_slice(&(i % 4000).to_be_bytes());
        let new = NewWatch {
            mailbox: [1; 16],
            hash: digest,
            token,
            notice: Some(vec![7; 2700]),
            expires: common::START + 1000,
            ip,
            subscriber: ip,
        };
        refused += usize::from(table.add(new).is_err());
    }
    let delta = rss_kib() - before;
    eprintln!(
        "watches: 100000 posted with 2000-byte tokens and 2700-byte notices, {} held (cap {cap}), {refused} refused, rss +{delta} KiB",
        table.len()
    );
    assert!(table.len() <= cap);
    assert!(delta < 200 * 1024, "{delta} KiB");
}

async fn pairing_flood() {
    let mut c = config();
    c.limits.max_pairs = 200;
    c.limits.ip_per_second = 100_000;
    c.limits.connections_per_ip = 100_000;
    c.limits.max_connections = 100_000;
    c.limits.pair_per_ip_hour = 100_000;
    let s = start(c).await;
    let before = rss_kib();
    let (mut held, mut refused) = (Vec::new(), 0usize);
    for _ in 0..400 {
        match tokio_tungstenite::connect_async(format!("ws://{}/v1/pair/code", s.addr)).await {
            Ok((mut ws, _)) => {
                let first = ws.next().await.unwrap().unwrap();
                let nameplate = match hf_proto::pairing::PairRelayFrame::decode(&first.into_data())
                {
                    Ok(hf_proto::pairing::PairRelayFrame::Allocated { nameplate, .. }) => nameplate,
                    other => panic!("{other:?}"),
                };
                held.push((ws, nameplate));
            }
            Err(_) => refused += 1,
        }
    }
    let mut peers = Vec::new();
    for (_, nameplate) in &held {
        let (ws, _) =
            tokio_tungstenite::connect_async(format!("ws://{}/v1/pair/{nameplate}", s.addr))
                .await
                .unwrap();
        peers.push(ws);
    }
    // Each inviter pushes 8 full frames that nobody reads: the queues and socket buffers fill up.
    for (ws, _) in &mut held {
        for _ in 0..8 {
            _ = tokio::time::timeout(
                std::time::Duration::from_millis(20),
                ws.send(Message::Binary(vec![1; 65535].into())),
            )
            .await;
        }
    }
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let delta = rss_kib() - before;
    eprintln!(
        "pairing: 400 code requests, {} channels held (cap 200), {refused} refused, 200 pairs each with 8 unread 64 KiB frames (relay and test clients together) rss +{delta} KiB",
        s.state.pairs.len()
    );
    assert_eq!(s.state.pairs.len(), 200);
    assert_eq!(refused, 200);
    assert!(delta < 400 * 1024, "{delta} KiB");
    drop(peers);
}

#[tokio::test]
async fn watches_and_pairing_channels_stay_bounded_under_a_flood() {
    watch_flood();
    pairing_flood().await;
}
