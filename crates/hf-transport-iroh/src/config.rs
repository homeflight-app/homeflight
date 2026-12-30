use std::fmt;
use std::sync::Arc;

use iroh::tls::CaTlsConfig;
use iroh::{EndpointId, RelayUrl, SecretKey};

/// The allow-list: true when the node id belongs to a known device card. It is asked during the handshake,
/// before any stream is read.
#[derive(Clone)]
pub struct Allow(pub Arc<dyn Fn(&EndpointId) -> bool + Send + Sync>);

impl fmt::Debug for Allow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Allow(..)")
    }
}

/// What a peer is told, by its node id.
type Say = dyn Fn(&EndpointId) -> Option<Vec<u8>> + Send + Sync;

/// What to say to a peer as soon as it is connected (§6.2 rule 8); `None` says nothing.
#[derive(Clone)]
pub struct Greet(pub Arc<Say>);

impl fmt::Debug for Greet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Greet(..)")
    }
}

/// How an endpoint is set up. There is no n0 DNS, pkarr or public relay: addresses come from the caller, our
/// relay and the local network.
#[derive(Debug, Clone)]
#[allow(clippy::struct_excessive_bools)] // independent switches, not states
pub struct Config {
    /// The iroh node key.
    pub secret_key: SecretKey,
    /// Our own `iroh-relay` servers. Empty means no relay.
    pub relays: Vec<RelayUrl>,
    /// Ask the router for a port mapping (`UPnP`, `NAT-PMP`, `PCP`).
    pub port_mapping: bool,
    /// Find peers on the local network (mDNS).
    pub mdns: bool,
    /// The app does that search and tells us (`Told`): no multicast socket of ours. Always so on iOS.
    pub told: bool,
    /// Use UDP sockets (IPv4 and IPv6). Off means relay only.
    pub direct: bool,
    /// Trust roots for the relay's TLS certificate; `None` keeps iroh's default.
    pub relay_ca: Option<CaTlsConfig>,
    /// Who may connect.
    pub allow: Allow,
    /// What each of them is told first.
    pub greet: Greet,
}

impl Config {
    /// Direct paths, port mapping and mDNS on, no relay, default trust roots.
    #[must_use]
    pub fn new(secret_key: SecretKey, allow: Allow) -> Self {
        Config {
            secret_key,
            relays: Vec::new(),
            port_mapping: true,
            mdns: true,
            told: cfg!(target_os = "ios"),
            direct: true,
            relay_ca: None,
            allow,
            greet: Greet(Arc::new(|_| None)),
        }
    }
}

/// True when the URL points at n0's public infrastructure.
#[must_use]
pub fn is_n0_host(url: &RelayUrl) -> bool {
    url.host_str().is_some_and(|h| {
        ["n0.computer", "iroh.link", "iroh.network"]
            .iter()
            .any(|d| h == *d || h.ends_with(&format!(".{d}")))
    })
}
