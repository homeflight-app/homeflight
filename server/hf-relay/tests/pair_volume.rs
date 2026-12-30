//! The pairing channel under load: both sides sending at once and the byte cap.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::time::Duration;

use common::{config, start};
use futures_util::{SinkExt, StreamExt};
use hf_proto::Error;
use hf_proto::pairing::PairRelayFrame;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

async fn open(addr: std::net::SocketAddr, path: &str) -> Ws {
    let url = format!("ws://{addr}/v1/pair/{path}");
    tokio_tungstenite::connect_async(url).await.unwrap().0
}

async fn frame(ws: &mut Ws) -> Option<PairRelayFrame> {
    loop {
        let next = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .ok()?;
        match next? {
            Ok(Message::Binary(b)) => return Some(PairRelayFrame::decode(&b).unwrap()),
            Ok(Message::Close(_)) | Err(_) => return None,
            Ok(_) => {}
        }
    }
}

/// Two participants on a code channel, past `peer-joined`.
async fn paired(addr: std::net::SocketAddr) -> (Ws, Ws) {
    let mut a = open(addr, "code").await;
    let Some(PairRelayFrame::Allocated { nameplate, .. }) = frame(&mut a).await else {
        panic!("no nameplate")
    };
    let mut b = open(addr, &nameplate).await;
    for ws in [&mut a, &mut b] {
        assert!(matches!(
            frame(ws).await,
            Some(PairRelayFrame::PeerJoined(_))
        ));
    }
    (a, b)
}

fn piece(side: u8, index: usize, len: usize) -> Vec<u8> {
    let mut out = vec![side; len];
    out[..8].copy_from_slice(&(index as u64).to_be_bytes());
    out
}

/// Sends `count` frames of `size` bytes from each side before either reads; returns what each received.
async fn both_ways(count: usize, size: usize) -> (usize, usize) {
    let server = start(config()).await;
    let (first, second) = paired(server.addr).await;
    let (mut a_tx, mut a_rx) = first.split();
    let (mut b_tx, mut b_rx) = second.split();
    let send_a = tokio::spawn(async move {
        for i in 0..count {
            a_tx.send(Message::Binary(piece(1, i, size).into()))
                .await
                .unwrap();
        }
        a_tx
    });
    let send_b = tokio::spawn(async move {
        for i in 0..count {
            b_tx.send(Message::Binary(piece(2, i, size).into()))
                .await
                .unwrap();
        }
        b_tx
    });
    let sent = tokio::time::timeout(Duration::from_secs(20), async {
        (send_a.await, send_b.await)
    })
    .await;
    let Ok((Ok(_a_tx), Ok(_b_tx))) = sent else {
        panic!("the sends did not finish: the channel is stuck")
    };
    let mut got = [0usize; 2];
    for (side, rx) in [(2u8, &mut a_rx), (1u8, &mut b_rx)] {
        while got[usize::from(side - 1)] < count {
            let next = tokio::time::timeout(Duration::from_secs(5), rx.next()).await;
            let Ok(Some(Ok(Message::Binary(message)))) = next else {
                break;
            };
            let Ok(PairRelayFrame::Peer(p)) = PairRelayFrame::decode(&message) else {
                break;
            };
            let i = got[usize::from(side - 1)];
            assert_eq!(p, piece(side, i, size), "frame {i} from side {side}");
            got[usize::from(side - 1)] += 1;
        }
    }
    (got[1], got[0])
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn both_sides_sending_40_frames_before_reading_get_all_of_them_in_order() {
    for size in [1000, 16_000, 60_000] {
        let (to_b, to_a) = both_ways(40, size).await;
        eprintln!("40 frames of {size} bytes each way: B got {to_b}, A got {to_a}");
        assert_eq!((to_b, to_a), (40, 40), "{size}-byte frames");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_side_that_sends_over_64_mib_is_closed_with_quota_exceeded() {
    let mut c = config();
    c.limits.ip_per_second = 10_000;
    let s = start(c).await;
    let (mut a, mut b) = paired(s.addr).await;
    let reader = tokio::spawn(async move {
        let mut bytes = 0u64;
        while let Some(PairRelayFrame::Peer(p)) = frame(&mut b).await {
            bytes += p.len() as u64;
        }
        bytes
    });
    let big = vec![5u8; 65535];
    for _ in 0..1025 {
        if a.send(Message::Binary(big.clone().into())).await.is_err() {
            break;
        }
    }
    let code = loop {
        match frame(&mut a).await {
            Some(PairRelayFrame::Closed { code, .. }) => break Some(code),
            Some(_) => {}
            None => break None,
        }
    };
    let forwarded = reader.await.unwrap();
    eprintln!("{forwarded} bytes forwarded before the cap, side closed with {code:?}");
    assert_eq!(code, Some(Error::QuotaExceeded));
    assert!(forwarded <= 64 << 20);
}
