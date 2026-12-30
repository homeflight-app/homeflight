//! State shared by the client handle, the live task and the pipe calls.

use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hf_proto::common::Hash32;
use hf_proto::relay::QuotaStatus;
use tokio::sync::watch;

use crate::config::{RelayConfig, RelayKeys};
use crate::error::ClientError;
use crate::tls;

/// Longest wait to open a TCP connection to the relay, TLS included: an unreachable relay fails the call.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Longest wait between two reads of a relay answer: a relay that stalls cannot hold a call forever.
const READ_TIMEOUT: Duration = Duration::from_mins(1);
/// Longest wait while no byte of a `PUT` moves. Nothing is seen of the last bytes on their way through the
/// relay to a slow receiver, so it is as long as the queue's own.
const PUT_SILENCE: Duration = Duration::from_mins(2);

/// [`PUT_SILENCE`], or in a debug build the seconds in `HF_TEST_STALL_SECS`.
pub(crate) fn put_silence() -> Duration {
    let set = std::env::var("HF_TEST_STALL_SECS").ok();
    let secs = set
        .filter(|_| cfg!(debug_assertions))
        .and_then(|s| s.parse().ok());
    secs.map_or(PUT_SILENCE, Duration::from_secs)
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The state of the live connection to the relay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionState {
    /// Connecting for the first time, or after a cut.
    Connecting,
    /// Welcomed by the relay.
    Up,
    /// The last try failed; it stays so until one succeeds.
    Down,
}

pub(crate) struct Core {
    pub config: RelayConfig,
    pub keys: RelayKeys,
    /// The clients of [`Core::http`] and [`Core::put`].
    clients: Mutex<(reqwest::Client, reqwest::Client)>,
    /// Another host for the relay's address, as [`Core::new`] took it.
    resolve: Option<(String, SocketAddr)>,
    pub tls: Arc<rustls::ClientConfig>,
    /// Relay time minus local time, seconds, learned from the live `challenge` and from `auth-failed`.
    skew: AtomicI64,
    /// The token hashes this device wants registered; they live on the relay only while connected.
    pub tokens: Mutex<BTreeSet<Hash32>>,
    pub quota: Mutex<Option<QuotaStatus>>,
    /// The `iroh-relay` of the capabilities last read.
    pub iroh_relay: Mutex<Option<String>>,
    /// The live connection's state, for the handle and the pipe calls.
    pub connection: watch::Sender<ConnectionState>,
    /// When the step began that a try at the live connection is in; `None` from its proof of work on.
    pub step: Mutex<Option<tokio::time::Instant>>,
}

fn clients(
    tls: &rustls::ClientConfig,
    resolve: Option<&(String, SocketAddr)>,
) -> Result<(reqwest::Client, reqwest::Client), ClientError> {
    let client = || {
        let builder = reqwest::Client::builder()
            .use_preconfigured_tls(tls.clone())
            .connect_timeout(CONNECT_TIMEOUT)
            // Owner headers are signed for the relay's origin: a redirect would carry them elsewhere.
            .redirect(reqwest::redirect::Policy::none());
        match resolve {
            Some((host, addr)) => builder.resolve(host, *addr),
            None => builder,
        }
    };
    let http = client().read_timeout(READ_TIMEOUT).build()?;
    Ok((http, client().build()?))
}

impl Core {
    pub(crate) fn new(
        config: RelayConfig,
        keys: RelayKeys,
        resolve: Option<(&str, SocketAddr)>,
    ) -> Result<Self, ClientError> {
        let secure = config.url.starts_with("https://");
        let plain_ok = config.dev && config.url.starts_with("http://");
        if !secure && !plain_ok {
            return Err(ClientError::Insecure);
        }
        let tls = tls::client_config(config.pinned_cert.as_deref())?;
        let resolve = resolve.map(|(host, addr)| (host.to_owned(), addr));
        let clients = Mutex::new(clients(&tls, resolve.as_ref())?);
        let connection = watch::Sender::new(ConnectionState::Connecting);
        Ok(Core {
            config,
            keys,
            clients,
            resolve,
            tls,
            skew: AtomicI64::new(0),
            tokens: Mutex::default(),
            quota: Mutex::default(),
            iroh_relay: Mutex::default(),
            connection,
            step: Mutex::default(),
        })
    }

    /// For every request but a `PUT`.
    pub(crate) fn http(&self) -> reqwest::Client {
        lock(&self.clients).0.clone()
    }

    /// For a `PUT`, which counts its own silence: [`READ_TIMEOUT`] would run while the body is sent.
    pub(crate) fn put(&self) -> reqwest::Client {
        lock(&self.clients).1.clone()
    }

    /// The next requests open connections of their own: those kept may be as dead as the live one was, and
    /// would only say so by hanging. What is under way goes on.
    pub(crate) fn forget_connections(&self) {
        if let Ok(new) = clients(&self.tls, self.resolve.as_ref()) {
            *lock(&self.clients) = new;
        }
    }

    fn local() -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
    }

    /// The relay's clock, as far as this device knows it.
    pub(crate) fn now(&self) -> u64 {
        let t = Self::local().saturating_add(self.skew.load(Ordering::Relaxed));
        u64::try_from(t).unwrap_or(0)
    }

    pub(crate) fn learn_time(&self, relay_time: u64) {
        let relay = i64::try_from(relay_time).unwrap_or(0);
        self.skew.store(relay - Self::local(), Ordering::Relaxed);
    }

    /// `http://host` becomes `ws://host`, `https` becomes `wss`.
    pub(crate) fn ws_url(&self) -> String {
        let rest = self
            .config
            .url
            .strip_prefix("http")
            .unwrap_or(&self.config.url);
        format!("ws{rest}/v1/live")
    }
}
