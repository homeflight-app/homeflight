//! A dev relay with push keys and a fake `hf-push`, and a sender paired with a device that is off.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hf_core::api::{Core, PairingStep, PushService};
use hf_core::state::{FileStore, State, Store};
use hf_core::vault::FileVault;
use hf_crypto::keys::PushSigningKey;
use hf_crypto::push::PushSecret;
use hf_proto::push::{PushKey, PushKeys, PushOutcome, PushRequest, PushResult};
use hf_relay::config::Config;
use hf_relay::state::{Clock, State as RelayState};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::runtime::Runtime;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use super::common::{Restartable, device, join_by_code, pipe_only};

pub fn store(home: &Path) -> State {
    let vault = Arc::new(FileVault::new(home.join("master.key")));
    FileStore::new(home.to_owned(), vault).load().unwrap()
}

/// Waits, at most a minute, until `done`.
pub async fn waits(what: &str, done: impl Fn() -> bool) {
    let wait = async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let wait = tokio::time::timeout(Duration::from_mins(1), wait).await;
    assert!(wait.is_ok(), "no {what}");
}

/// Answers one push with `Sent` and hands it on.
async fn answer(mut stream: TcpStream, seen: UnboundedSender<PushRequest>) {
    let mut buf = Vec::new();
    let body = loop {
        let mut chunk = [0u8; 4096];
        let n = stream.read(&mut chunk).await.unwrap_or(0);
        if n == 0 {
            return;
        }
        buf.extend_from_slice(&chunk[..n]);
        let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") else {
            continue;
        };
        let head = String::from_utf8_lossy(&buf[..end]).to_lowercase();
        let len = head
            .lines()
            .find_map(|l| l.strip_prefix("content-length: "));
        let len: usize = len.unwrap().parse().unwrap();
        if buf.len() >= end + 4 + len {
            break buf[end + 4..end + 4 + len].to_vec();
        }
    };
    _ = seen.send(PushRequest::decode(&body).unwrap());
    let result = PushResult {
        outcome: PushOutcome::Sent,
        ..PushResult::default()
    }
    .encode();
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        result.len()
    );
    _ = stream.write_all(head.as_bytes()).await;
    _ = stream.write_all(&result).await;
}

/// `a`, started, and `b`, off, paired through a relay whose watches the test can count.
pub struct Setup {
    pub a: Core,
    pub b: Core,
    pub relay: super::common::Relay,
    state: Arc<RelayState>,
    runtime: Option<Runtime>,
    addr: SocketAddr,
    secret: PushSecret,
    watch_max: usize,
    push_url: String,
    seen: UnboundedReceiver<PushRequest>,
}

/// The relay at `addr` in a runtime of its own, so that dropping it cuts every connection.
fn serve(
    addr: SocketAddr,
    secret: &PushSecret,
    watch_max: usize,
    push_url: &str,
) -> (Runtime, Arc<RelayState>, SocketAddr) {
    let runtime = Runtime::new().unwrap();
    // The runtime that held the address is still closing it.
    let listener = (0..200).find_map(|_| {
        std::net::TcpListener::bind(addr)
            .inspect_err(|_| std::thread::sleep(Duration::from_millis(10)))
            .ok()
    });
    let listener = listener.expect("the address is free within 2 s");
    listener.set_nonblocking(true).unwrap();
    let addr = listener.local_addr().unwrap();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let list = PushKeys {
        keys: vec![PushKey {
            key_id: secret.key_id(),
            recipient: secret.recipient(),
            not_after: now + 30 * 24 * 3600,
            ..PushKey::default()
        }],
        issued: now,
        ..PushKeys::default()
    };
    let signer = PushSigningKey::from_seed(&hf_relay::keys::DEV_SIGNER_SEED);
    let mut config = Config {
        origin: format!("http://{addr}"),
        push_keys_hex: Some(hex::encode(signer.sign(list).encode())),
        push_url: Some(push_url.to_owned()),
        ..Config::default()
    };
    config.pow.bits = 4;
    config.pow.memory_kib = 8;
    config.limits.ip_per_second = 10_000;
    config.limits.watch_max = watch_max;
    let state = RelayState::new(config, Clock::manual(now).0).unwrap();
    let served = Arc::clone(&state);
    runtime.spawn(async move {
        let listener = TcpListener::from_std(listener).unwrap();
        hf_relay::serve(listener, served).await
    });
    (runtime, state, addr)
}

impl Setup {
    pub async fn new(phone: bool, watch_max: usize) -> Setup {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let push_url = format!("http://{}/push", listener.local_addr().unwrap());
        let (sender, seen) = unbounded_channel();
        tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                tokio::spawn(answer(stream, sender.clone()));
            }
        });
        let secret = PushSecret::generate(1);
        let any = SocketAddr::from(([127, 0, 0, 1], 0));
        let (runtime, state, addr) = serve(any, &secret, watch_max, &push_url);
        let url = format!("http://{addr}");
        let homes = tempfile::TempDir::new().unwrap();
        let (a, mut a_steps) = device(&homes.path().join("a"), "a", &url).await;
        let (b, mut b_steps) = device(&homes.path().join("b"), "b", &url).await;
        if phone {
            a.set_push_token(PushService::Fcm, "fcm-token", "project", false)
                .await
                .unwrap();
        }
        let (a_id, b_id) = join_by_code(&a, &mut a_steps, &b).await;
        for (core, id, steps) in [(&a, a_id, &mut a_steps), (&b, b_id, &mut b_steps)] {
            while !matches!(steps.next().await, PairingStep::Emojis { .. }) {}
            core.pair_confirm(&id, true);
        }
        for steps in [&mut a_steps, &mut b_steps] {
            while !matches!(steps.next().await, PairingStep::Paired { .. }) {}
        }
        pipe_only(&a, &url).await;
        pipe_only(&b, &url).await;
        a.start().await;
        let mut server = Restartable::start();
        server.stop();
        let relay = super::common::Relay {
            server,
            homes,
            a_events: a_steps,
            b_events: b_steps,
        };
        Setup {
            a,
            b,
            relay,
            state,
            runtime: Some(runtime),
            addr,
            secret,
            watch_max,
            push_url,
            seen,
        }
    }

    pub fn home(&self, name: &str) -> PathBuf {
        self.relay.homes.path().join(name)
    }

    pub fn watches(&self) -> usize {
        self.state.watches.len()
    }

    /// A new relay, with nothing kept, on the same address.
    pub fn restart_relay(&mut self) {
        if let Some(old) = self.runtime.take() {
            old.shutdown_background();
        }
        let (runtime, state, _) = serve(self.addr, &self.secret, self.watch_max, &self.push_url);
        self.runtime = Some(runtime);
        self.state = state;
    }

    /// The notice of the next push, within a minute.
    pub async fn wake(&mut self) -> Vec<u8> {
        let next = tokio::time::timeout(Duration::from_mins(1), self.seen.recv()).await;
        next.expect("a push within a minute")
            .unwrap()
            .notice
            .unwrap()
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}
