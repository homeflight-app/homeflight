//! The `iroh-relay` a relay announces (wire §8.13 key 7): taken by `set_relay` and by a running service.
// A build without iroh keeps none.
#![cfg(feature = "iroh")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use common::{CHILD, Steps, delivered, device, join_by_code, needs_multicast, run_child, until};
use hf_core::api::{Core, FileSource, PairingStep, RelayConfig};
use hf_core::state::{FileStore, IrohRelay, Store};
use hf_core::vault::FileVault;
use hf_relay::config::Config;
use hf_relay::state::{Clock, State};
use iroh_relay::server::{RelayConfig as IrohConfig, Server, ServerConfig};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio::runtime::Runtime;

/// Iroh relays nobody answers at.
const ONE: &str = "http://127.0.0.1:9";
const OTHER: &str = "http://127.0.0.1:10";

/// A relay that announces an iroh relay, in its own runtime: stopping it cuts every connection.
struct Announcer {
    addr: SocketAddr,
    runtime: Option<Runtime>,
}

impl Announcer {
    async fn start(iroh: Option<&str>) -> Self {
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
        let mut relay = Announcer {
            addr,
            runtime: None,
        };
        relay.announce(iroh).await;
        relay
    }

    fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    fn stop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }

    /// Starts it again on the same address, announcing `iroh`.
    async fn announce(&mut self, iroh: Option<&str>) {
        self.stop();
        let runtime = Runtime::new().unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let listener = loop {
            let addr = self.addr;
            match runtime.spawn(TcpListener::bind(addr)).await.unwrap() {
                Ok(listener) => break listener,
                Err(e) => assert!(Instant::now() < deadline, "{e}"),
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        self.addr = listener.local_addr().unwrap();
        let mut config = Config {
            origin: self.url(),
            iroh_relay: iroh.map(str::to_owned),
            ..Config::default()
        };
        config.pow.bits = 4;
        config.pow.memory_kib = 8;
        config.limits.ip_per_second = 10_000;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let state = State::new(config, Clock::manual(now.as_secs()).0).unwrap();
        runtime.spawn(async move { hf_relay::serve(listener, state).await });
        self.runtime = Some(runtime);
    }
}

impl Drop for Announcer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn kept(home: &Path) -> Option<IrohRelay> {
    let vault = Arc::new(FileVault::new(home.join("master.key")));
    let state = FileStore::new(home.to_owned(), vault).load().unwrap();
    state.iroh_relay
}

fn kept_url(home: &Path) -> Option<String> {
    kept(home).map(|iroh| iroh.url)
}

async fn set(core: &Core, url: String, iroh: Option<&str>) {
    let relay = RelayConfig {
        url,
        dev: true,
        pin_cert: None,
        iroh_relay: iroh.map(str::to_owned),
        iroh_pin_cert: None,
    };
    core.set_relay(relay).await.unwrap();
}

async fn becomes(home: &Path, url: Option<&str>) {
    let taken = async {
        while kept_url(home).as_deref() != url {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let taken = tokio::time::timeout(Duration::from_secs(30), taken).await;
    assert!(taken.is_ok(), "stays {:?}, not {url:?}", kept_url(home));
}

/// Until the running service of `core` is connected to its relay, and what it heard there is saved.
async fn settled(core: &Core) {
    let up = async {
        while !core.diagnostics().relay_connected {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let up = tokio::time::timeout(Duration::from_secs(30), up).await;
    up.expect("connected within 30 s");
    tokio::time::sleep(Duration::from_secs(1)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn set_relay_takes_the_announced_one_unless_one_is_given() {
    let mut relay = Announcer::start(Some(ONE)).await;
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    let (core, _steps) = device(home, "a", &relay.url()).await;
    assert_eq!(kept_url(home).as_deref(), Some(ONE));
    set(&core, relay.url(), Some(OTHER)).await;
    assert_eq!(kept_url(home).as_deref(), Some(OTHER));
    set(&core, relay.url(), None).await;
    assert_eq!(kept_url(home).as_deref(), Some(ONE));
    // Another relay, which has none: the first one's is dropped.
    let without = Announcer::start(None).await;
    set(&core, without.url(), None).await;
    assert_eq!(kept_url(home), None);
    for bad in ["not a url", "https://euw1-1.relay.iroh.network"] {
        relay.announce(Some(bad)).await;
        set(&core, relay.url(), None).await;
        assert_eq!(kept_url(home), None, "{bad}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_home_from_before_takes_it_at_start_and_a_changed_one_later() {
    let mut relay = Announcer::start(Some(ONE)).await;
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    let (core, _steps) = device(home, "a", &relay.url()).await;
    core.edit_state(|state| state.iroh_relay = None)
        .await
        .unwrap();
    core.start().await;
    becomes(home, Some(ONE)).await;
    core.stop().await;
    core.start().await;
    settled(&core).await;
    relay.announce(Some(OTHER)).await;
    becomes(home, Some(OTHER)).await;
    // No more than one change an hour: a relay that announces another each time restarts nothing else.
    settled(&core).await;
    relay.announce(Some(ONE)).await;
    settled(&core).await;
    assert_eq!(kept_url(home).as_deref(), Some(OTHER));
    core.stop().await;
    relay.announce(None).await;
    core.start().await;
    becomes(home, None).await;
    core.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn one_given_stays_while_the_service_runs() {
    let relay = Announcer::start(Some(ONE)).await;
    let tmp = TempDir::new().unwrap();
    let (core, _steps) = device(tmp.path(), "a", &relay.url()).await;
    set(&core, relay.url(), Some(OTHER)).await;
    core.start().await;
    settled(&core).await;
    let iroh = kept(tmp.path()).unwrap();
    assert_eq!((iroh.url.as_str(), iroh.announced), (OTHER, false));
    core.stop().await;
}

/// `a` and `b`, paired through `relay` and started.
async fn pair(homes: &Path, relay: &Announcer) -> [(Core, Steps); 2] {
    let (a, mut a_steps) = device(&homes.join("a"), "a", &relay.url()).await;
    let (b, mut b_steps) = device(&homes.join("b"), "b", &relay.url()).await;
    let (a_id, b_id) = join_by_code(&a, &mut a_steps, &b).await;
    for (core, id, steps) in [(&a, a_id, &mut a_steps), (&b, b_id, &mut b_steps)] {
        let step = steps.next().await;
        assert!(matches!(step, PairingStep::Emojis { .. }), "{step:?}");
        core.pair_confirm(&id, true);
    }
    for steps in [&mut a_steps, &mut b_steps] {
        let step = steps.next().await;
        assert!(matches!(step, PairingStep::Paired { .. }), "{step:?}");
    }
    for core in [&a, &b] {
        core.start().await;
        settled(core).await;
    }
    [(a, a_steps), (b, b_steps)]
}

/// Sends a small file from `a` to `b`: how long until it is confirmed.
async fn arrives(homes: &Path, a: &Core, name: &str) -> Duration {
    let path = homes.join(name);
    std::fs::write(&path, name).unwrap();
    let start = Instant::now();
    let files = vec![FileSource::Path(path)];
    let id = a.send_files("b", files).await.unwrap();
    until(a, &id, delivered).await;
    let took = start.elapsed();
    let got = std::fs::read(homes.join("b/inbox").join(name)).unwrap();
    assert_eq!(got, name.as_bytes());
    took
}

/// An `iroh-relay` on this machine and its URL.
async fn iroh_server() -> (Server, String) {
    let mut config = ServerConfig::default();
    config.relay = Some(IrohConfig::new((Ipv4Addr::LOCALHOST, 0)));
    let server = Server::spawn(config).await.unwrap();
    let url = format!("http://{}", server.http_addr().unwrap());
    (server, url)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_goes_by_the_announced_one_alone() {
    if std::env::var_os(CHILD).is_none() {
        let name = "a_file_goes_by_the_announced_one_alone";
        return run_child(name, &[(CHILD, "1"), ("HF_TEST_NO_LAN", "1")]);
    }
    let (_server, iroh) = iroh_server().await;
    let mut relay = Announcer::start(Some(&iroh)).await;
    let tmp = TempDir::new().unwrap();
    let [(a, _a), (b, _b)] = pair(tmp.path(), &relay).await;
    // Neither the pipe nor the local network is left.
    relay.stop();
    arrives(tmp.path(), &a, "by-iroh.txt").await;
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dead_one_stops_neither_the_pipe_nor_the_local_network() {
    let name = "a_dead_one_stops_neither_the_pipe_nor_the_local_network";
    let child = std::env::var_os(CHILD).is_some();
    if !child {
        run_child(name, &[(CHILD, "1"), ("HF_TEST_NO_LAN", "told")]);
        if !needs_multicast(name).await {
            return;
        }
    }
    let mut relay = Announcer::start(Some(ONE)).await;
    let tmp = TempDir::new().unwrap();
    let [(a, _a), (b, _b)] = pair(tmp.path(), &relay).await;
    // In the child only the pipe is left; here, only the local network.
    if !child {
        relay.stop();
    }
    let took = arrives(tmp.path(), &a, "dead.txt").await;
    // What the direct way may take to connect, with or without an iroh relay, and the send itself.
    assert!(took < Duration::from_secs(14), "{took:?}");
    a.stop().await;
    b.stop().await;
}

#[test]
fn only_https_and_never_n0_without_dev() {
    for bad in [
        ONE,
        "ws://127.0.0.1:9",
        "ftp://iroh.example",
        "https://a.n0.computer",
    ] {
        assert!(hf_core::net::iroh_relay(bad, false, None).is_err(), "{bad}");
    }
    assert!(hf_core::net::iroh_relay("https://iroh.example", false, None).is_ok());
}

#[test]
fn one_kept_from_before_is_the_users() {
    for old in [
        r#""https://i.example""#,
        r#"{"url":"https://i.example","pin_cert":null}"#,
    ] {
        let iroh: IrohRelay = serde_json::from_str(old).unwrap();
        assert!(!iroh.announced, "{old}");
    }
}
