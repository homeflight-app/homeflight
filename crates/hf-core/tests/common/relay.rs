//! The in-process relay of the tests, which can end and start again.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hf_relay::config::Config;
use hf_relay::state::{Clock, State};
use tokio::net::TcpListener;
use tokio::runtime::Runtime;

use super::bind;

/// An in-process relay on `127.0.0.1`, its `origin` its own URL, and its base URL.
pub async fn start_relay() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (state, _) = relay_state(url.clone(), None, None, false);
    tokio::spawn(serve(listener, state));
    url
}

/// A new relay, with nothing registered, whose origin is `url`, giving `quota` bytes a day; it announces itself as
/// the iroh relay with `iroh`. And its clock.
fn relay_state(
    url: String,
    quota: Option<u64>,
    pair_secs: Option<u64>,
    iroh: bool,
) -> (Arc<State>, Arc<AtomicU64>) {
    let mut config = Config {
        iroh_relay: iroh.then(|| url.clone()),
        origin: url,
        ..Config::default()
    };
    // A registration that finishes at once, and no limits in the way of the test.
    config.pow.bits = 4;
    config.pow.memory_kib = 8;
    config.limits.ip_per_second = 10_000;
    config.limits.pair_per_ip_hour = 10_000;
    config.limits.pair_invite_per_ip_hour = 10_000;
    if let Some(secs) = pair_secs {
        config.timing.pair_secs = secs;
    }
    if let Some(quota) = quota {
        config.limits.free_quota = quota;
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let (clock, time) = Clock::manual(now);
    (State::new(config, clock).unwrap(), time)
}

async fn serve(listener: TcpListener, state: Arc<State>) {
    let _ = hf_relay::serve(listener, state).await;
}

/// A relay in its own runtime, so that dropping it cuts every connection.
pub struct Restartable {
    pub url: String,
    pub addr: SocketAddr,
    runtime: Option<Runtime>,
    state: Option<(Arc<State>, Arc<AtomicU64>)>,
    iroh: bool,
    quota: Option<u64>,
    pair_secs: Option<u64>,
}

impl Restartable {
    pub fn start() -> Self {
        Self::start_with_quota(None)
    }

    pub fn start_with_quota(quota: Option<u64>) -> Self {
        Self::start_with(quota, None, false)
    }

    /// One that is the iroh relay too.
    pub fn start_with_iroh(quota: u64) -> Self {
        Self::start_with(Some(quota), None, true)
    }

    /// One that closes a lone participant's channel after `secs`.
    pub fn start_short_channels(secs: u64) -> Self {
        Self::start_with(None, Some(secs), false)
    }

    fn start_with(quota: Option<u64>, pair_secs: Option<u64>, iroh: bool) -> Self {
        let mut relay = Restartable {
            url: String::new(),
            addr: SocketAddr::from(([127, 0, 0, 1], 0)),
            runtime: None,
            state: None,
            iroh,
            quota,
            pair_secs,
        };
        relay.run();
        relay
    }

    /// With `url`, where a proxy in front of it is, as its origin.
    pub fn start_behind(url: String) -> Self {
        let mut relay = Self::start_with_quota(None);
        relay.url = url;
        relay.restart();
        relay
    }

    fn run(&mut self) {
        let runtime = Runtime::new().unwrap();
        let listener = {
            let _inside = runtime.enter();
            // Another origin than its address: a proxy is in front.
            if self.url.is_empty() || self.url.ends_with(&self.addr.to_string()) {
                TcpListener::from_std(bind::retrying(self.addr)).unwrap()
            } else {
                bind::narrow(self.addr)
            }
        };
        self.addr = listener.local_addr().unwrap();
        if self.url.is_empty() {
            self.url = format!("http://{}", self.addr);
        }
        let state = relay_state(self.url.clone(), self.quota, self.pair_secs, self.iroh);
        runtime.spawn(serve(listener, Arc::clone(&state.0)));
        self.state = Some(state);
        self.runtime = Some(runtime);
    }

    pub fn state(&self) -> &State {
        &self.state.as_ref().unwrap().0
    }

    /// The seconds of its clock.
    pub fn time(&self) -> &AtomicU64 {
        &self.state.as_ref().unwrap().1
    }

    /// Has its clock, which stands still, go on from here.
    pub fn tick(&self) {
        let time = Arc::clone(&self.state.as_ref().unwrap().1);
        self.runtime.as_ref().unwrap().spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                time.fetch_add(1, Ordering::Relaxed);
            }
        });
    }

    /// How many live connections it holds now: one per connected mailbox unless a home opened more.
    pub fn live_connections(&self) -> usize {
        let state = self.state();
        state.config.limits.max_connections - state.connections.available_permits()
    }

    /// Ends the relay and every connection to it.
    pub fn stop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }

    /// Starts it again on the same address.
    pub fn restart(&mut self) {
        self.stop();
        self.run();
    }
}

impl Drop for Restartable {
    fn drop(&mut self) {
        self.stop();
    }
}
