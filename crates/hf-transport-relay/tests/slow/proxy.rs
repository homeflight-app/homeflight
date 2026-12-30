//! A TCP proxy in front of a relay whose speed the test sets, each way. `hf-core`'s tests use it too.
#![allow(clippy::unwrap_used)]

use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpSocket;

/// The speed at which the bytes have really stopped, until another is set.
pub const STOPPED: u64 = 1;

/// The bytes per second of each connection, towards the relay and back; 0 is as fast as it goes.
#[derive(Clone, Default)]
pub struct Speed {
    pub up: Arc<AtomicU64>,
    pub down: Arc<AtomicU64>,
    /// The bytes that went towards the relay, on all connections.
    pub sent: Arc<AtomicU64>,
    /// The path of each `PUT` that began towards it, in order.
    pub puts: Arc<Mutex<Vec<String>>>,
}

/// What the proxy's own sockets hold: as little as a slow line does.
const HELD: u32 = 64 * 1024;

/// A socket on `127.0.0.1` for [`slow_proxy`], bound and not yet taking connections, and its address.
pub fn front() -> (TcpSocket, SocketAddr) {
    let socket = TcpSocket::new_v4().unwrap();
    socket.set_recv_buffer_size(HELD).unwrap();
    socket.bind(SocketAddr::from(([127, 0, 0, 1], 0))).unwrap();
    let addr = socket.local_addr().unwrap();
    (socket, addr)
}

/// Forwards what comes to `front` to `target` at the returned speed.
pub fn slow_proxy(front: TcpSocket, target: SocketAddr) -> Speed {
    let listener = front.listen(64).unwrap();
    let speed = Speed::default();
    let Speed {
        up,
        down,
        sent,
        puts,
    } = speed.clone();
    tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            let (up, down) = (Arc::clone(&up), Arc::clone(&down));
            let (sent, puts) = (Arc::clone(&sent), Arc::clone(&puts));
            tokio::spawn(async move {
                let relay = TcpSocket::new_v4().unwrap();
                relay.set_send_buffer_size(HELD).unwrap();
                relay.set_recv_buffer_size(HELD).unwrap();
                let relay = relay.connect(target).await.unwrap();
                let (from_client, to_client) = client.into_split();
                let (from_relay, to_relay) = relay.into_split();
                tokio::select! {
                    () = copy_seen(from_client, to_relay, up, |bytes| {
                        sent.fetch_add(bytes.len() as u64, Ordering::Relaxed);
                        note_puts(bytes, &puts);
                    }) => {}
                    () = copy(from_relay, to_client, down) => {}
                }
            });
        }
    });
    speed
}

/// Copies until either end closes, at `rate` as in [`Speed`].
pub async fn copy(from: impl AsyncRead + Unpin, to: impl AsyncWrite + Unpin, rate: Arc<AtomicU64>) {
    copy_seen(from, to, rate, |_| {}).await;
}

fn note_puts(bytes: &[u8], puts: &Mutex<Vec<String>>) {
    for at in (0..bytes.len()).filter(|&i| bytes[i..].starts_with(b"PUT /")) {
        let path = bytes[at + 4..]
            .split(|&b| b == b' ')
            .next()
            .unwrap_or_default();
        let path = String::from_utf8_lossy(path).into_owned();
        puts.lock().unwrap().push(path);
    }
}

async fn copy_seen(
    mut from: impl AsyncRead + Unpin,
    mut to: impl AsyncWrite + Unpin,
    rate: Arc<AtomicU64>,
    mut seen: impl FnMut(&[u8]),
) {
    let mut buf = [0u8; 8 * 1024];
    while let Ok(n @ 1..) = from.read(&mut buf).await {
        while rate.load(Ordering::Relaxed) == STOPPED {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let rate = rate.load(Ordering::Relaxed);
        if let Some(millis) = (n as u64 * 1000).checked_div(rate) {
            tokio::time::sleep(Duration::from_millis(millis)).await;
        }
        if to.write_all(&buf[..n]).await.is_err() {
            return;
        }
        seen(&buf[..n]);
    }
}
