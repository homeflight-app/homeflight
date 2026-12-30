//! A fake `hf-push` (as `server/hf-relay/tests/fake_push`), a relay that uses it, and a phone paired
//! with a PC through them.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hf_core::api::{Core, FileSource, PairingStep, Platform, PushService, RelayConfig};
use hf_core::state::{Device, FileStore, State, Store};
use hf_core::vault::FileVault;
use hf_crypto::keys::PushSigningKey;
use hf_crypto::push::PushSecret;
use hf_proto::push::{PushKey, PushKeys, PushOutcome, PushRequest, PushResult};
use hf_relay::config::Config;
use hf_relay::state::{Clock, State as RelayState};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use super::{Steps, join_by_code, options};

/// What the fake `hf-push` was asked, and what it answers.
pub struct FakePush {
    pub seen: UnboundedReceiver<PushRequest>,
    /// The answers to the next requests; `Sent` when there is none.
    pub outcomes: Arc<Mutex<VecDeque<PushOutcome>>>,
}

impl FakePush {
    /// The next wake, within 30 s.
    pub async fn wake(&mut self) -> PushRequest {
        let next = tokio::time::timeout(Duration::from_secs(30), self.seen.recv()).await;
        next.expect("a wake within 30 s").unwrap()
    }
}

async fn answer(mut stream: TcpStream, seen: UnboundedSender<PushRequest>, outcome: PushOutcome) {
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
        let mut lines = head.lines();
        let len = lines.find_map(|l| l.strip_prefix("content-length: "));
        let len: usize = len.unwrap().parse().unwrap();
        if buf.len() >= end + 4 + len {
            break buf[end + 4..end + 4 + len].to_vec();
        }
    };
    _ = seen.send(PushRequest::decode(&body).unwrap());
    let result = PushResult {
        outcome,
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

async fn fake_push() -> (String, FakePush) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/push", listener.local_addr().unwrap());
    let (sender, seen) = unbounded_channel();
    let outcomes = Arc::new(Mutex::new(VecDeque::new()));
    let next = Arc::clone(&outcomes);
    tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let outcome = next.lock().unwrap().pop_front();
            let outcome = outcome.unwrap_or(PushOutcome::Sent);
            tokio::spawn(answer(stream, sender.clone(), outcome));
        }
    });
    (url, FakePush { seen, outcomes })
}

/// The way to the relay: shut, a request for its `hf-push` keys gets no answer.
#[derive(Default)]
pub struct Keys {
    pub shut: AtomicBool,
    /// While set, a request for them waits.
    pub held: AtomicBool,
    /// The requests that got none.
    pub refused: AtomicUsize,
    /// While set, what the relay answers on a pairing channel takes 300 ms to arrive.
    pub far: AtomicBool,
    /// The channels asked for while `far`.
    pub channels: AtomicUsize,
}

/// Passes every connection of `front` on to `relay`, but those for the keys while `keys` is shut.
async fn gate(front: TcpListener, relay: std::net::SocketAddr, keys: Arc<Keys>) {
    const ASKED: &[u8] = b"GET /v1/capabilities";
    loop {
        let (mut client, _) = front.accept().await.unwrap();
        let keys = Arc::clone(&keys);
        tokio::spawn(async move {
            let mut first = [0; ASKED.len()];
            while client
                .peek(&mut first)
                .await
                .is_ok_and(|n| n > 0 && n < ASKED.len())
            {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            if first == ASKED && keys.shut.load(Ordering::SeqCst) {
                keys.refused.fetch_add(1, Ordering::SeqCst);
                return;
            }
            while first == ASKED && keys.held.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let mut server = TcpStream::connect(relay).await.unwrap();
            if !first.starts_with(b"GET /v1/pair/") || !keys.far.load(Ordering::SeqCst) {
                _ = tokio::io::copy_bidirectional(&mut client, &mut server).await;
                return;
            }
            keys.channels.fetch_add(1, Ordering::SeqCst);
            let ((mut asks, mut hears), (mut answers, mut takes)) =
                (client.split(), server.split());
            let late = async {
                tokio::time::sleep(Duration::from_millis(300)).await;
                tokio::io::copy(&mut answers, &mut hears).await
            };
            tokio::select! {
                _ = tokio::io::copy(&mut asks, &mut takes) => {}
                _ = late => {}
            }
        });
    }
}

/// A dev relay that wakes through a fake `hf-push` and holds a `PUT` for `pipe_wait` seconds.
pub async fn push_relay(
    secret: &PushSecret,
    pipe_wait: u64,
    keys: Arc<Keys>,
) -> (String, FakePush) {
    let (push_url, push) = fake_push().await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let front = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", front.local_addr().unwrap());
    tokio::spawn(gate(front, listener.local_addr().unwrap(), keys));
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
        origin: url.clone(),
        push_keys_hex: Some(hex::encode(signer.sign(list).encode())),
        push_url: Some(push_url),
        ..Config::default()
    };
    config.pow.bits = 4;
    config.pow.memory_kib = 8;
    config.limits.ip_per_second = 10_000;
    config.limits.pipe_wait_secs = pipe_wait;
    let state = RelayState::new(config, Clock::manual(now).0).unwrap();
    tokio::spawn(async move { hf_relay::serve(listener, state).await });
    (url, push)
}

pub fn store(home: &Path) -> FileStore {
    let vault = Arc::new(FileVault::new(home.join("master.key")));
    FileStore::new(home.to_owned(), vault)
}

pub fn state(home: &Path) -> State {
    store(home).load().unwrap()
}

/// The first device `home` paired with: the phone's is the PC and the PC's is the phone.
pub fn peer(home: &Path) -> Device {
    state(home).devices.remove(0)
}

/// Whether the phone gave the guardian of `homes` what it wakes it with.
fn known_to_guardian(homes: &TempDir) -> bool {
    let phone = state(&homes.path().join("phone")).devices.remove(1);
    let office = state(&homes.path().join("office")).devices.remove(1);
    let given = phone.wake_sent != 0 && phone.registered != 0;
    given && !office.wake_tokens.is_empty() && office.push_registration.is_some()
}

/// A `Core` whose iroh finds no way, so that every object goes by the pipe.
pub async fn open(home: &Path, platform: Platform, url: &str) -> (Core, Steps) {
    let (mut options, steps) = options(home);
    options.platform = platform;
    let core = Core::open(options).unwrap();
    let relay = RelayConfig {
        url: url.to_owned(),
        dev: true,
        pin_cert: None,
        iroh_relay: Some("http://127.0.0.1:9".into()),
        iroh_pin_cert: None,
    };
    core.set_relay(relay).await.unwrap();
    (core, steps)
}

async fn pair(pc: &Core, pc_steps: &mut Steps, phone: &Core, steps: &mut Steps) {
    let (a, b) = join_by_code(pc, pc_steps, phone).await;
    while !matches!(pc_steps.next().await, PairingStep::Emojis { .. }) {}
    while !matches!(steps.next().await, PairingStep::Emojis { .. }) {}
    pc.pair_confirm(&a, true);
    phone.pair_confirm(&b, true);
    while !matches!(pc_steps.next().await, PairingStep::Paired { .. }) {}
    while !matches!(steps.next().await, PairingStep::Paired { .. }) {}
}

/// An Android phone with a push token and a PC, paired by code; the phone then sleeps.
pub struct Asleep {
    pub push: FakePush,
    pub phone: Core,
    pub phone_steps: Steps,
    pub pc: Core,
    /// A second PC of the user, on and holding for others; only with a guardian.
    pub guardian: Option<Core>,
    pub homes: TempDir,
    pub keys: Arc<Keys>,
}

impl Asleep {
    pub async fn new(pipe_wait: u64) -> Asleep {
        Self::open(pipe_wait, false, Platform::Linux, Platform::Android).await
    }

    pub async fn with_guardian(pipe_wait: u64) -> Asleep {
        Self::open(pipe_wait, true, Platform::Linux, Platform::Android).await
    }

    /// With both platforms chosen: `pc` is the sender's and `phone` the sleeping one's.
    pub async fn between(pipe_wait: u64, pc: Platform, phone: Platform) -> Asleep {
        Self::open(pipe_wait, false, pc, phone).await
    }

    async fn open(pipe_wait: u64, guarded: bool, sender: Platform, asleep: Platform) -> Asleep {
        let keys = Arc::new(Keys::default());
        let secret = PushSecret::generate(1);
        let (url, push) = push_relay(&secret, pipe_wait, Arc::clone(&keys)).await;
        let homes = TempDir::new().unwrap();
        let (pc, mut pc_steps) = open(&homes.path().join("pc"), sender, &url).await;
        let (phone, mut steps) = open(&homes.path().join("phone"), asleep, &url).await;
        for (core, platform) in [(&phone, asleep), (&pc, sender)] {
            let (service, token) = match platform {
                Platform::Android | Platform::AndroidTablet => (PushService::Fcm, "fcm-token"),
                Platform::Ios => (PushService::Apns, "apns-token"),
                _ => continue,
            };
            core.set_push_token(service, token, "project", false)
                .await
                .unwrap();
        }
        pc.start().await;
        phone.start().await;
        pair(&pc, &mut pc_steps, &phone, &mut steps).await;
        let mut guardian = None;
        if guarded {
            let home = homes.path().join("office");
            let (office, mut office_steps) = open(&home, Platform::Linux, &url).await;
            office.start().await;
            pair(&pc, &mut pc_steps, &office, &mut office_steps).await;
            pair(&office, &mut office_steps, &phone, &mut steps).await;
            guardian = Some(office);
        }
        let paired = Asleep {
            push,
            phone,
            phone_steps: steps,
            pc,
            guardian,
            homes,
            keys,
        };
        let (pc_home, phone_home) = (paired.pc_home(), paired.homes.path().join("phone"));
        // Only a PC keeps a registration.
        let registers = matches!(sender, Platform::Linux);
        let refilled = async {
            while peer(&pc_home).wake_tokens.is_empty()
                || peer(&phone_home).wake_sent == 0
                || (registers
                    && (peer(&pc_home).push_registration.is_none()
                        || peer(&phone_home).registered == 0))
                || (guarded && !known_to_guardian(&paired.homes))
            {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        };
        // A control that left before the other side saved the pair goes again after 30 s.
        let refilled = tokio::time::timeout(Duration::from_secs(45), refilled).await;
        refilled.expect("wake tokens within 45 s");
        paired.phone.stop().await;
        // The relay sees the connection gone.
        tokio::time::sleep(Duration::from_secs(1)).await;
        paired
    }

    pub fn pc_home(&self) -> PathBuf {
        self.homes.path().join("pc")
    }

    /// The PC sends a file named `name` to the phone: the send's id.
    pub async fn send(&self, name: &str) -> String {
        let file = self.homes.path().join(name);
        std::fs::write(&file, name).unwrap();
        let to = peer(&self.pc_home()).identity;
        let files = vec![FileSource::Path(file)];
        self.pc.send_files(&to, files).await.unwrap()
    }
}
