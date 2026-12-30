//! The local search done by the app: iOS allows no multicast socket without an entitlement, so the app
//! searches through Bonjour and tells us what it finds. What it tells is only an address: the handshake
//! proves who is there.

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;

use iroh::address_lookup::{AddressLookup, Error, Item};
use iroh::{EndpointId, SecretKey};
use n0_future::boxed::BoxStream;
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::peers::{Addrs, Shared, items};

/// How long an address is kept without being told again.
const KEPT: Duration = Duration::from_mins(2);

static GLOBAL: LazyLock<Told> = LazyLock::new(Told::default);

/// What the app has told us. Clones share it.
#[derive(Debug, Clone)]
pub struct Told(Arc<Inner>);

#[derive(Debug)]
struct Inner {
    shared: Shared,
    /// When each known peer was last told of.
    news: Mutex<HashMap<EndpointId, Instant>>,
}

impl Default for Told {
    fn default() -> Self {
        Told(Arc::new(Inner {
            // Nobody's id: the app is trusted not to tell us about ourselves, and dialling it does nothing.
            shared: Shared::new(SecretKey::generate().public()),
            news: Mutex::default(),
        }))
    }
}

impl Told {
    /// The one table of the process: it outlives every endpoint, so a new bind knows what was told before.
    #[must_use]
    pub fn global() -> Told {
        GLOBAL.clone()
    }

    /// `instance` is at `addresses`, each `ip:port` or `[v6]:port`; none means it is gone. What does not
    /// parse, and link-local IPv6, is ignored.
    pub fn found(&self, instance: &str, addresses: &[String]) {
        self.found_at(instance, addresses, Instant::now());
    }

    fn found_at(&self, instance: &str, addresses: &[String], now: Instant) {
        let instance = instance.to_ascii_lowercase();
        let Some(id) = (instance.len() == 52)
            .then(|| instance.parse::<EndpointId>().ok())
            .flatten()
        else {
            return;
        };
        self.lapse(now);
        let usable: Vec<(IpAddr, u16)> = addresses
            .iter()
            .filter_map(|a| a.parse::<SocketAddr>().ok())
            .filter(|a| !matches!(a.ip(), IpAddr::V6(v6) if v6.is_unicast_link_local()))
            .filter(|a| a.port() != 0 && !a.ip().is_unspecified() && !a.ip().is_multicast())
            .map(|a| (a.ip(), a.port()))
            .collect();
        // Nothing usable in what was said is not the same as gone.
        if usable.is_empty() && !addresses.is_empty() {
            return;
        }
        self.0.shared.heard(&instance, &usable);
        if self.0.shared.peers().known.contains_key(&id) {
            self.news().insert(id, now);
        }
    }

    fn news(&self) -> std::sync::MutexGuard<'_, HashMap<EndpointId, Instant>> {
        self.0.news.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lapse(&self, now: Instant) {
        self.news().retain(|id, told| {
            let mut peers = self.0.shared.peers();
            if now.saturating_duration_since(*told) >= KEPT {
                peers.known.remove(id);
            }
            peers.known.contains_key(id)
        });
    }

    fn resolve_at(&self, id: EndpointId, now: Instant) -> mpsc::Receiver<Addrs> {
        self.lapse(now);
        self.0.shared.resolve(id)
    }
}

impl AddressLookup for Told {
    fn resolve(&self, id: EndpointId) -> Option<BoxStream<Result<Item, Error>>> {
        Some(items(id, self.resolve_at(id, Instant::now())))
    }
}
