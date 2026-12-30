//! A send left in the server mailbox of the receiver's relay, and pulled when the receiver connects
//! (§8.10).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use common::{Steps, delivered, join_by_code, no_spools, options, spools, until};
use hf_core::api::{Core, Direction, Event, FileSource, PairingStep, Platform, RelayConfig};
use hf_core::state::{FileStore, PairKind, Store};
use hf_core::vault::FileVault;
use hf_delivery::{SendState, WaitReason};
use hf_relay::config::Config;
use hf_relay::state::{Clock, State as RelayState};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const OPENS: SendState = SendState::Waiting(WaitReason::OpensApp);

/// A relay behind a proxy that counts the requests for mailbox routes.
struct Relay {
    url: String,
    state: Arc<RelayState>,
    asked: Arc<AtomicUsize>,
    /// It takes no new connection.
    down: Arc<AtomicBool>,
}

async fn count(client: TcpStream, to: std::net::SocketAddr, asked: Arc<AtomicUsize>) {
    let server = TcpStream::connect(to).await.unwrap();
    let ((mut up_from, mut down_to), (mut down_from, mut up_to)) =
        (client.into_split(), server.into_split());
    tokio::spawn(async move {
        _ = tokio::io::copy(&mut down_from, &mut down_to).await;
    });
    let mut chunk = vec![0; 64 * 1024];
    let mut tail = Vec::new();
    loop {
        let n = up_from.read(&mut chunk).await.unwrap_or(0);
        if n == 0 || up_to.write_all(&chunk[..n]).await.is_err() {
            return;
        }
        tail.extend_from_slice(&chunk[..n]);
        let found = tail.windows(12).filter(|w| w == b"/v1/mailbox/").count();
        asked.fetch_add(found, Ordering::SeqCst);
        let keep = tail.len().saturating_sub(11);
        tail.drain(..keep);
    }
}

/// `per_mailbox` is what the mailbox holds for one device; `None` for a relay without mailbox.
async fn relay(per_mailbox: Option<u64>) -> Relay {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let front = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", front.local_addr().unwrap());
    let mut config = Config {
        origin: url.clone(),
        ..Config::default()
    };
    config.pow.bits = 4;
    config.pow.memory_kib = 8;
    config.limits.ip_per_second = 10_000;
    config.limits.pipe_wait_secs = 2;
    config.mailbox.enabled = per_mailbox.is_some();
    config.mailbox.per_mailbox_bytes = per_mailbox.unwrap_or(0);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let state = RelayState::new(config, Clock::manual(now.as_secs()).0).unwrap();
    let asked = Arc::new(AtomicUsize::new(0));
    let (to, counted) = (listener.local_addr().unwrap(), Arc::clone(&asked));
    let down = Arc::new(AtomicBool::new(false));
    let closed = Arc::clone(&down);
    tokio::spawn(async move {
        loop {
            let (client, _) = front.accept().await.unwrap();
            if !closed.load(Ordering::SeqCst) {
                tokio::spawn(count(client, to, Arc::clone(&counted)));
            }
        }
    });
    let serving = Arc::clone(&state);
    tokio::spawn(async move { hf_relay::serve(listener, serving).await });
    Relay {
        url,
        state,
        asked,
        down,
    }
}

struct Pair {
    relay: Relay,
    homes: TempDir,
    phone: Core,
    pc: Core,
    pc_steps: Steps,
}

/// A home with no direct path, so that the relay is the only way.
async fn open(home: &Path, name: &str, platform: Platform, url: &str) -> (Core, Steps) {
    let (mut options, steps) = options(home);
    options.platform = platform;
    let core = Core::open(options).unwrap();
    core.set_name(name).await.unwrap();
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

impl Pair {
    /// An iPhone and a PC, paired; the PC then stops.
    async fn new(per_mailbox: Option<u64>) -> Pair {
        let relay = relay(per_mailbox).await;
        let homes = TempDir::new().unwrap();
        let (phone, mut steps) = open(
            &homes.path().join("phone"),
            "phone",
            Platform::Ios,
            &relay.url,
        )
        .await;
        let (pc, mut pc_steps) =
            open(&homes.path().join("pc"), "pc", Platform::Linux, &relay.url).await;
        phone.start().await;
        pc.start().await;
        let (a, b) = join_by_code(&phone, &mut steps, &pc).await;
        for (core, id, steps) in [(&phone, a, &mut steps), (&pc, b, &mut pc_steps)] {
            while !matches!(steps.next().await, PairingStep::Emojis { .. }) {}
            core.pair_confirm(&id, true);
        }
        for steps in [&mut steps, &mut pc_steps] {
            while !matches!(steps.next().await, PairingStep::Paired { .. }) {}
        }
        let pair = Pair {
            relay,
            homes,
            phone,
            pc,
            pc_steps,
        };
        if per_mailbox.is_some() {
            pair.registered().await;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        pair.pc.stop().await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        pair
    }

    /// Waits for the PC to have left its token hashes at the relay.
    async fn registered(&self) {
        let file = self.homes.path().join("pc/mailbox.json");
        let left = async {
            while !fs::read_to_string(&file).is_ok_and(|t| t.len() > 2) {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        };
        let left = tokio::time::timeout(Duration::from_secs(20), left).await;
        left.expect("the tokens at the relay within 20 s");
    }

    async fn send(&self) -> String {
        let file = self.homes.path().join("file.txt");
        fs::write(&file, "file.txt").unwrap();
        let vault = Arc::new(FileVault::new(self.homes.path().join("phone/master.key")));
        let state = FileStore::new(self.homes.path().join("phone"), vault);
        let to = state.load().unwrap().devices.remove(0).identity;
        let files = vec![FileSource::Path(file)];
        self.phone.send_files(&to, files).await.unwrap()
    }

    fn holds(&self) -> usize {
        self.relay.state.store.holders().len()
    }

    async fn emptied(&self) {
        let gone = async {
            while self.holds() > 0 {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        };
        let gone = tokio::time::timeout(Duration::from_mins(1), gone).await;
        gone.expect("the mailbox is emptied");
    }

    fn received(&self) -> usize {
        let listed = self.pc.transfers().into_iter();
        listed
            .filter(|t| t.direction == Direction::Received)
            .count()
    }

    fn files(&self) -> Vec<String> {
        let Ok(entries) = fs::read_dir(self.homes.path().join("pc/inbox")) else {
            return Vec::new();
        };
        let entries = entries.flatten().filter(|e| e.path().is_file());
        entries
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_iphone_sender_leaves_the_send_in_the_mailbox_and_it_arrives_later() {
    let mut pair = Pair::new(Some(1 << 20)).await;
    let id = pair.send().await;
    until(&pair.phone, &id, |s| *s == OPENS).await;
    assert_eq!(pair.holds(), 1);
    pair.pc.start().await;
    assert_eq!(pair.pc_steps.transfer().await.names, ["file.txt"]);
    until(&pair.phone, &id, delivered).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_mailbox_is_emptied_after_the_ack() {
    let pair = Pair::new(Some(1 << 20)).await;
    let id = pair.send().await;
    until(&pair.phone, &id, |s| *s == OPENS).await;
    pair.pc.start().await;
    pair.emptied().await;
    until(&pair.phone, &id, delivered).await;
    assert_eq!(pair.files(), ["file.txt"]);
    no_spools(&pair.homes.path().join("phone")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_that_came_by_the_mailbox_is_not_delivered_twice() {
    let mut pair = Pair::new(Some(1 << 20)).await;
    let id = pair.send().await;
    until(&pair.phone, &id, |s| *s == OPENS).await;
    // The sender is away when the receiver takes it: the `ack` is lost.
    pair.phone.stop().await;
    pair.pc.start().await;
    assert_eq!(pair.pc_steps.transfer().await.names, ["file.txt"]);
    // It sends again by the pipe, to the receiver that has it.
    pair.phone.start().await;
    until(&pair.phone, &id, delivered).await;
    assert_eq!(pair.received(), 1);
    assert_eq!(pair.files(), ["file.txt"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_send_does_not_arrive_from_the_mailbox() {
    let pair = Pair::new(Some(1 << 20)).await;
    let id = pair.send().await;
    until(&pair.phone, &id, |s| *s == OPENS).await;
    pair.phone.cancel(&id).await.unwrap();
    // The `cancel` is put in the mailbox too.
    tokio::time::sleep(Duration::from_secs(3)).await;
    pair.pc.start().await;
    pair.emptied().await;
    assert_eq!(pair.received(), 0);
    assert!(pair.files().is_empty());
}

/// A phone without a network, whose app then ends.
#[tokio::test(flavor = "multi_thread")]
async fn a_send_cancelled_offline_is_withdrawn_from_the_mailbox_later() {
    let pair = Pair::new(Some(1 << 20)).await;
    let id = pair.send().await;
    until(&pair.phone, &id, |s| *s == OPENS).await;
    pair.relay.down.store(true, Ordering::SeqCst);
    pair.phone.cancel(&id).await.unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    pair.phone.stop().await;
    let bytes = || pair.relay.state.store.bytes();
    let before = bytes();
    pair.relay.down.store(false, Ordering::SeqCst);
    pair.phone.start().await;
    let put = async {
        while bytes() <= before {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    let put = tokio::time::timeout(Duration::from_mins(1), put).await;
    put.expect("the `cancel` in the mailbox within 60 s");
    pair.pc.start().await;
    pair.emptied().await;
    assert_eq!(pair.received(), 0);
    assert!(pair.files().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_to_a_device_removed_since_does_not_arrive_from_the_mailbox() {
    let pair = Pair::new(Some(1 << 20)).await;
    let id = pair.send().await;
    until(&pair.phone, &id, |s| *s == OPENS).await;
    let to = pair.phone.destinations().remove(0).id;
    pair.phone.remove_destination(&to).await.unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    // The PC does not hear that it was removed.
    pair.phone.stop().await;
    pair.pc.start().await;
    pair.emptied().await;
    assert_eq!(pair.received(), 0);
    assert!(pair.files().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_first_send_stays_in_the_mailbox_until_the_user_accepts() {
    let mut pair = Pair::new(Some(1 << 20)).await;
    let home = pair.homes.path().join("pc");
    let vault = Arc::new(FileVault::new(home.join("master.key")));
    let store = FileStore::new(home, vault);
    let mut state = store.load().unwrap();
    state.devices[0].kind = PairKind::Person;
    state.devices[0].accepted = false;
    store.save(&state).unwrap();
    let id = pair.send().await;
    until(&pair.phone, &id, |s| *s == OPENS).await;
    pair.pc.start().await;
    while !matches!(pair.pc_steps.event().await, Event::FirstSend { .. }) {}
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(pair.holds(), 1);
    assert!(pair.files().is_empty());
    assert!(!pair.homes.path().join("pc/inbox/.homeflight").exists());
    pair.pc.accept_first(&id, true).await.unwrap();
    pair.emptied().await;
    until(&pair.phone, &id, delivered).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_full_mailbox_falls_back_to_the_queue() {
    let pair = Pair::new(Some(1)).await;
    let id = pair.send().await;
    until(&pair.phone, &id, |s| {
        *s == SendState::Waiting(WaitReason::DeviceOn)
    })
    .await;
    assert_eq!(pair.holds(), 0);
    assert_eq!(spools(&pair.homes.path().join("phone")), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_touches_mailbox_routes_on_a_relay_without_it() {
    let mut pair = Pair::new(None).await;
    let id = pair.send().await;
    until(&pair.phone, &id, |s| {
        *s == SendState::Waiting(WaitReason::DeviceOn)
    })
    .await;
    pair.pc.start().await;
    assert_eq!(pair.pc_steps.transfer().await.names, ["file.txt"]);
    until(&pair.phone, &id, delivered).await;
    assert_eq!(pair.relay.asked.load(Ordering::SeqCst), 0);
}
