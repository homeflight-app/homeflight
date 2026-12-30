//! Configuration: a TOML file. Keys and provider credentials are files named here, read at start.

use std::net::SocketAddr;

use serde::Deserialize;

/// The whole configuration. Every field has a default, so an empty file is valid in development.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Development setup: a random wake-token key when none is given, provider URL overrides allowed.
    pub dev: bool,
    /// Address of the internal HTTP server (only `hf-relay` reaches it).
    pub listen: SocketAddr,
    /// Production listens on a loopback address unless this says that the network keeps everything but
    /// `hf-relay` out (a container network that only the relay joins, the port not published).
    pub allow_remote_listen: bool,
    /// File holding the 64 hex digits of the secret shared with `hf-relay` (§11.3 rule 5); production needs it.
    pub relay_secret_file: Option<String>,
    /// Keys each rate-limit table holds before new keys share buckets, and MACs the replay cache holds.
    pub max_tracked: usize,
    /// Private wake-token keys; several while a key is being rotated out (§11.1).
    pub keys: Vec<KeyFile>,
    /// APNs credentials.
    pub apns: Option<Apns>,
    /// FCM credentials.
    pub fcm: Option<Fcm>,
}

/// `[[keys]]`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyFile {
    /// The key id of §11.1.
    pub id: u64,
    /// File holding the `AGE-SECRET-KEY-1...` string.
    pub file: String,
}

/// `[apns]`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Apns {
    /// The `.p8` signing key (PEM).
    pub key_file: String,
    /// Key id of the `.p8`.
    pub key_id: String,
    /// Apple team id.
    pub team_id: String,
    /// The apps (`apns-topic`) this key may push to; a token for any other is refused.
    pub topics: Vec<String>,
    /// Production host override, `dev` only.
    pub production_url: Option<String>,
    /// Sandbox host override, `dev` only.
    pub sandbox_url: Option<String>,
}

/// `[fcm]`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fcm {
    /// The service-account JSON.
    pub service_account_file: String,
    /// The FCM project id; a token for any other is refused.
    pub project: String,
    /// FCM API host override, `dev` only.
    pub api_url: Option<String>,
    /// OAuth token endpoint override, `dev` only.
    pub token_url: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            dev: false,
            listen: SocketAddr::from(([127, 0, 0, 1], 8081)),
            allow_remote_listen: false,
            relay_secret_file: None,
            max_tracked: 100_000,
            keys: Vec::new(),
            apns: None,
            fcm: None,
        }
    }
}

impl Config {
    /// Parses and checks `file`.
    ///
    /// # Errors
    /// A message (no secret in it) for bad TOML, and in production for missing keys or credentials and for
    /// development-only overrides.
    pub fn load(file: &str) -> Result<Config, String> {
        let config: Config = toml::from_str(file).map_err(|_| "config file is not valid")?;
        if config.max_tracked == 0 {
            return Err("max_tracked is zero".into());
        }
        let mut ids: Vec<u64> = config.keys.iter().map(|k| k.id).collect();
        ids.sort_unstable();
        if ids.windows(2).any(|w| w[0] == w[1]) {
            return Err("two [[keys]] have the same id".into());
        }
        if config.dev {
            return Ok(config);
        }
        config.check_production()?;
        Ok(config)
    }

    /// Production: keys, a provider, no overrides, the relay secret, a loopback listen unless allowed.
    fn check_production(&self) -> Result<(), String> {
        if self.keys.is_empty() {
            return Err("no [[keys]]; set dev = true only for development".into());
        }
        if self.apns.is_none() && self.fcm.is_none() {
            return Err("neither [apns] nor [fcm] is configured".into());
        }
        let overrides = self
            .apns
            .as_ref()
            .is_some_and(|a| a.production_url.is_some() || a.sandbox_url.is_some())
            || self
                .fcm
                .as_ref()
                .is_some_and(|f| f.api_url.is_some() || f.token_url.is_some());
        if overrides {
            return Err("provider URL overrides need dev = true".into());
        }
        if self.relay_secret_file.is_none() {
            return Err("no relay_secret_file, the secret shared with hf-relay".into());
        }
        if !self.listen.ip().is_loopback() && !self.allow_remote_listen {
            return Err(
                "listen is not a loopback address; set allow_remote_listen = true only on a \
                        network that hf-relay alone joins"
                    .into(),
            );
        }
        let apns_bad = self.apns.as_ref().is_some_and(|a| {
            a.key_id.is_empty() || a.team_id.is_empty() || a.topics.iter().all(String::is_empty)
        });
        if apns_bad || self.fcm.as_ref().is_some_and(|f| f.project.is_empty()) {
            return Err("[apns] needs key_id, team_id and topics; [fcm] needs project".into());
        }
        Ok(())
    }
}
