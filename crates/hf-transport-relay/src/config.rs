//! Configuration and keys of a relay client.

use std::time::Duration;

use hf_crypto::keys::{MailboxKey, NodeKey};

/// Where the relay is and how the client reconnects.
#[derive(Debug, Clone)]
pub struct RelayConfig {
    /// Base URL of the relay, such as `https://relay.example`; `http` is refused unless `dev` is set.
    pub url: String,
    /// The origin the signatures cover (§8.3, §8.4): what the relay calls its `origin`.
    pub origin: String,
    /// Allows `http://` (and so `ws://`) relays: tests and local development only.
    pub dev: bool,
    /// A DER certificate to trust instead of the web roots, which are then ignored; for a relay with its
    /// own certificate (tests use a self-signed relay).
    pub pinned_cert: Option<Vec<u8>>,
    /// First wait before a reconnect; it doubles up to `reconnect_max`, with jitter.
    pub reconnect_min: Duration,
    /// Longest wait before a reconnect.
    pub reconnect_max: Duration,
}

impl RelayConfig {
    /// A configuration with the default reconnect backoff (1 s up to 60 s).
    #[must_use]
    pub fn new(url: impl Into<String>, origin: impl Into<String>) -> Self {
        RelayConfig {
            url: url.into().trim_end_matches('/').to_owned(),
            origin: origin.into(),
            dev: false,
            pinned_cert: None,
            reconnect_min: Duration::from_secs(1),
            reconnect_max: Duration::from_mins(1),
        }
    }
}

/// The keys a device uses on one relay.
#[derive(Debug)]
pub struct RelayKeys {
    /// Mailbox key: owner requests, live hello, quota proofs.
    pub mailbox: MailboxKey,
    /// iroh node key: the node proof of the hello.
    pub node: NodeKey,
}
