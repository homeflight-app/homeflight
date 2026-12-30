//! An in-process relay (dev config), a TCP proxy that can cut connections, and client helpers.
#![allow(
    dead_code,
    missing_docs,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::missing_panics_doc,
    clippy::must_use_candidate
)]

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::Duration;

use hf_crypto::ids;
use hf_crypto::keys::{MailboxKey, NodeKey, Signer};
use hf_proto::common::Id16;
use hf_relay::config::Config;
use hf_relay::state::{Clock, State};
use hf_transport_relay::{Event, RelayClient, RelayConfig, RelayKeys};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, mpsc};
use tokio::task::JoinHandle;

pub const ORIGIN: &str = "https://relay.test";
pub const START: u64 = 1_800_000_000;
pub const T: Id16 = [7; 16];

pub struct Rig {
    pub addr: SocketAddr,
    pub state: Arc<State>,
    pub time: Arc<AtomicU64>,
    pub proxy: Proxy,
}

/// Forwards TCP to the relay until told to cut every open connection.
pub struct Proxy {
    pub addr: SocketAddr,
    cut: Arc<Notify>,
    _task: JoinHandle<()>,
}

impl Proxy {
    pub fn cut(&self) {
        self.cut.notify_waiters();
    }
}

async fn proxy(target: SocketAddr) -> Proxy {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let cut = Arc::new(Notify::new());
    let c = cut.clone();
    let task = tokio::spawn(async move {
        loop {
            let Ok((mut a, _)) = listener.accept().await else {
                return;
            };
            let c = c.clone();
            tokio::spawn(async move {
                let Ok(mut b) = TcpStream::connect(target).await else {
                    return;
                };
                tokio::select! {
                    _ = tokio::io::copy_bidirectional(&mut a, &mut b) => {}
                    () = c.notified() => {}
                }
            });
        }
    });
    Proxy {
        addr,
        cut,
        _task: task,
    }
}

pub async fn rig(edit: impl FnOnce(&mut Config)) -> Rig {
    let mut c = Config {
        origin: ORIGIN.to_owned(),
        ..Config::default()
    };
    c.pow.memory_kib = 8;
    c.pow.bits = 6;
    c.limits.pipe_wait_secs = 5;
    c.limits.ip_per_second = 10_000;
    c.limits.mailbox_per_second = 10_000;
    edit(&mut c);
    let (clock, time) = Clock::manual(START);
    let state = State::new(c, clock).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(hf_relay::serve(listener, state.clone()));
    Rig {
        addr,
        state,
        time,
        proxy: proxy(addr).await,
    }
}

pub fn keys(seed: u8) -> RelayKeys {
    RelayKeys {
        mailbox: MailboxKey::from_seed(&[seed; 32]),
        node: NodeKey::generate().unwrap(),
    }
}

pub fn mailbox_id(seed: u8) -> Id16 {
    ids::mailbox_id(&MailboxKey::from_seed(&[seed; 32]).public())
}

pub fn config(addr: SocketAddr) -> RelayConfig {
    let mut c = RelayConfig::new(format!("http://{addr}"), ORIGIN);
    c.dev = true;
    c.reconnect_min = Duration::from_millis(50);
    c.reconnect_max = Duration::from_millis(200);
    c
}

/// A client connected straight to the relay.
pub async fn client(rig: &Rig, seed: u8) -> (RelayClient, mpsc::Receiver<Event>) {
    RelayClient::connect(config(rig.addr), keys(seed))
        .await
        .unwrap()
}

pub async fn wait_for<F: FnMut(&Event) -> bool>(rx: &mut mpsc::Receiver<Event>, mut f: F) -> Event {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let e = rx.recv().await.expect("events end");
            if f(&e) {
                return e;
            }
        }
    })
    .await
    .expect("event within 10 s")
}

pub fn pattern(len: usize, offset: u64) -> Vec<u8> {
    (0..len as u64)
        .map(|i| ((i + offset).wrapping_mul(31) % 251) as u8)
        .collect()
}
