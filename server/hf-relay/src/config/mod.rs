//! Configuration: a TOML file, with environment variables `HF_RELAY__SECTION__KEY=value` on top.

mod production;
mod trusted;

pub use trusted::ProxyNet;

use std::net::SocketAddr;
use std::path::PathBuf;

use serde::Deserialize;

/// The whole configuration. Every field has a default, so an empty file is valid.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Development setup: keys not configured are made at start. Without it the relay refuses to start
    /// unless `push_keys_hex` is given.
    pub dev: bool,
    /// Address the HTTP server listens on (behind the reverse proxy).
    pub listen: SocketAddr,
    /// The relay origin clients sign (`https://host[:port]`).
    pub origin: String,
    /// Addresses or networks of the reverse proxy, as `address` or `address/prefix`. Only a connection
    /// from one of them is believed when it sends `X-Forwarded-For` (the last entry of the last line is
    /// the client).
    pub trusted_proxies: Vec<ProxyNet>,
    /// Clients connect to `listen` directly, with no reverse proxy: production then runs without
    /// `trusted_proxies`.
    pub direct: bool,
    /// Proof-of-work parameters published in `/v1/capabilities` (§8.5).
    pub pow: Pow,
    /// Rate limits, caps and quotas.
    pub limits: Limits,
    /// The server mailbox (compiled but disabled).
    pub mailbox: Mailbox,
    /// Live connection timing (§8.4).
    pub timing: Timing,
    /// The public URL where iroh's relay protocol is served (`routes::iroh`), announced to the devices.
    pub iroh_relay: Option<String>,
    /// `http://host:port/push` of `hf-push` on the internal network (§11.3); wakes and watches fail without it.
    pub push_url: Option<String>,
    /// File holding the 64 hex digits of the secret shared with `hf-push` (§11.3 rule 5); production needs it
    /// with `push_url`.
    pub push_secret_file: Option<String>,
    /// The secret read from `push_secret_file`.
    #[serde(skip)]
    pub push_secret: Option<crate::push::Secret>,
    /// Hex of the encoded `signed-push-keys` from `hf-push`; a development key list when absent.
    pub push_keys_hex: Option<String>,
}

/// `[pow]`.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Pow {
    /// Argon2id memory, KiB.
    pub memory_kib: u64,
    /// Argon2id iterations.
    pub iterations: u64,
    /// Leading zero bits required.
    pub bits: u64,
}

/// `[limits]`.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    /// Requests per second per IP, with a burst of ten times that.
    pub ip_per_second: u32,
    /// New registrations per hour per IP.
    pub registrations_per_ip_hour: u32,
    /// Messages and owner requests per second per mailbox.
    pub mailbox_per_second: u32,
    /// Mailboxes kept in RAM.
    pub max_mailboxes: usize,
    /// Simultaneous live and pairing connections, authenticated or not. Each may take about 60 KiB (its
    /// buffers and one unfinished frame), so the memory of the process has to hold that many.
    pub max_connections: usize,
    /// Pairs of a `PUT` and a `GET` moving bytes at once, a quarter of them at most for the senders of one IP
    /// prefix. Each may take about 2.5 MiB, so the memory of the process has to hold that many too.
    pub max_pipes: usize,
    /// Keys each rate limiter and the replay set may hold.
    pub max_tracked: usize,
    /// Seconds a mailbox without a connection stays registered.
    pub mailbox_ttl_secs: u64,
    /// Pipe wait, seconds (§8.13 limits); also how long a sent wake lets a `PUT` through (§8.6 rule 1).
    pub pipe_wait_secs: u64,
    /// Free quota, bytes per day.
    pub free_quota: u64,
    /// Bytes per second one send token may forward on the pipe; 0 is no cap.
    pub pipe_bytes_per_second: u64,
    /// Largest pipe object, bytes; 0 for the limits of §6.1 (head 4 MiB, chunk 16 MiB + 16 KiB).
    /// Honoured only with `dev = true`.
    pub pipe_object_max: u64,
    /// IPv6 addresses count per prefix of this many bits (IPv4 per address).
    pub ipv6_prefix: u8,
    /// Simultaneous live and pairing connections per IPv6 prefix, and four times that per IPv4 address.
    pub connections_per_ip: usize,
    /// Token hashes held for all connected mailboxes together (about 66 bytes each in RAM).
    pub max_token_hashes: usize,
    /// Argon2id verifications running at once.
    pub pow_concurrency: usize,
    /// Watches held in RAM (§8.7 rule 5).
    pub watch_max: usize,
    /// Allocations and joins of pairing channels per hour per IP prefix, and four times that per IPv6 /48
    /// (§9.3 rule 3).
    pub pair_per_ip_hour: u32,
    /// Joins of an invitation channel per hour per IP prefix, and four times that per IPv6 /48.
    pub pair_invite_per_ip_hour: u32,
    /// Code channels held at once, and invite channels separately, burned ones included.
    pub max_pairs: usize,
    /// Requests to `hf-push` and live queries in flight at once.
    pub push_concurrency: usize,
}

/// `[mailbox]`.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Mailbox {
    /// Serves `/v1/mailbox/...` (§8.10). Off by default.
    pub enabled: bool,
    /// Largest transfer stored, bytes (`capabilities` key 6.5).
    pub transfer_max: u64,
    /// Bytes stored per mailbox.
    pub per_mailbox_bytes: u64,
    /// Bytes stored for all mailboxes.
    pub total_bytes: u64,
    /// Seconds an object is kept (`HOLD_TTL`).
    pub hold_ttl_secs: u64,
    /// Directory where objects and their deadlines are kept across a restart; without it the
    /// store is only in RAM.
    pub data_dir: Option<PathBuf>,
}

/// `[timing]`, seconds.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Timing {
    /// The device must send `hello` within this time, the proof of work of a new one included.
    pub hello_secs: u64,
    /// WebSocket ping interval.
    pub ping_secs: u64,
    /// A connection silent for this long is closed.
    pub idle_secs: u64,
    /// Life of a pairing channel (§9.3 rule 3).
    pub pair_secs: u64,
    /// How long a query waits for the device's reply (§8.9 rule 2).
    pub query_secs: u64,
    /// A frame the device does not take within this time closes its connection, and a request body that does
    /// not arrive within it is refused.
    pub send_secs: u64,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            dev: false,
            listen: SocketAddr::from(([127, 0, 0, 1], 8080)),
            origin: "https://relay.example".to_owned(),
            trusted_proxies: Vec::new(),
            direct: false,
            pow: Pow::default(),
            limits: Limits::default(),
            mailbox: Mailbox::default(),
            timing: Timing::default(),
            iroh_relay: None,
            push_url: None,
            push_secret_file: None,
            push_secret: None,
            push_keys_hex: None,
        }
    }
}

impl Default for Mailbox {
    fn default() -> Self {
        Mailbox {
            enabled: false,
            transfer_max: 64 << 20,
            per_mailbox_bytes: 256 << 20,
            total_bytes: 1 << 30,
            hold_ttl_secs: 24 * 3600,
            data_dir: None,
        }
    }
}

impl Default for Pow {
    fn default() -> Self {
        Pow {
            memory_kib: 4096,
            iterations: 1,
            bits: 7,
        }
    }
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            ip_per_second: 20,
            registrations_per_ip_hour: 30,
            mailbox_per_second: 10,
            max_mailboxes: 200_000,
            max_connections: 20_000,
            max_pipes: 256,
            max_tracked: 100_000,
            mailbox_ttl_secs: 30 * 24 * 3600,
            pipe_wait_secs: 50,
            free_quota: 200 << 20,
            pipe_bytes_per_second: 0,
            pipe_object_max: 0,
            ipv6_prefix: 64,
            connections_per_ip: 50,
            max_token_hashes: 1_000_000,
            pow_concurrency: 4,
            watch_max: 16384,
            pair_per_ip_hour: 30,
            pair_invite_per_ip_hour: 120,
            max_pairs: 1000,
            push_concurrency: 32,
        }
    }
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            hello_secs: 60,
            ping_secs: 30,
            idle_secs: 90,
            pair_secs: 600,
            query_secs: 10,
            send_secs: 10,
        }
    }
}

impl Config {
    /// Parses `file` (TOML, possibly empty) and applies the `(name, value)` environment pairs whose name
    /// starts with `HF_RELAY__`: `HF_RELAY__POW__BITS=5` sets `pow.bits`.
    ///
    /// # Errors
    /// A message naming the problem, without values.
    pub fn load(
        file: &str,
        env: impl IntoIterator<Item = (String, String)>,
    ) -> Result<Config, String> {
        let mut table: toml::Table = file.parse().map_err(|_| "config file is not TOML")?;
        for (name, value) in env {
            let Some(path) = name.strip_prefix("HF_RELAY__") else {
                continue;
            };
            let parts: Vec<String> = path.split("__").map(str::to_lowercase).collect();
            let parsed = format!("v = {value}")
                .parse::<toml::Table>()
                .ok()
                .and_then(|mut t| t.remove("v"))
                .unwrap_or(toml::Value::String(value));
            set(&mut table, &parts, parsed);
        }
        if let Some(toml::Value::Array(items)) = table.get("trusted_proxies") {
            for item in items {
                if let Some(text) = item.as_str() {
                    text.parse::<ProxyNet>()?;
                }
            }
        }
        let mut config: Config = table.try_into().map_err(|_| "config has a bad field")?;
        if let Some(path) = &config.push_secret_file {
            let mut text =
                std::fs::read_to_string(path).map_err(|_| "cannot read push_secret_file")?;
            config.push_secret = crate::push::Secret::from_hex(&text);
            zeroize::Zeroize::zeroize(&mut text);
            if config.push_secret.is_none() {
                return Err("push_secret_file must hold 64 hex digits".into());
            }
        }
        config.validate()?;
        config.check_production()?;
        Ok(config)
    }

    /// Values the relay cannot run with: zeros and proof-of-work parameters outside the caps.
    fn validate(&self) -> Result<(), String> {
        if self
            .push_url
            .as_deref()
            .is_some_and(|u| crate::push::split_url(u).is_none())
        {
            return Err("push_url must be http://host:port/path".into());
        }
        let l = &self.limits;
        let counts = [
            l.ip_per_second as usize,
            l.registrations_per_ip_hour as usize,
            l.mailbox_per_second as usize,
            l.max_mailboxes,
            l.max_connections,
            l.max_pipes,
            l.max_tracked,
            l.connections_per_ip,
            l.max_token_hashes,
            l.pow_concurrency,
            l.watch_max,
            l.pair_per_ip_hour as usize,
            l.pair_invite_per_ip_hour as usize,
            l.max_pairs,
            l.push_concurrency,
        ];
        let times = [
            self.timing.hello_secs,
            self.timing.ping_secs,
            self.timing.idle_secs,
            self.timing.pair_secs,
            self.timing.send_secs,
            self.timing.query_secs,
            self.mailbox.hold_ttl_secs,
        ];
        if counts.contains(&0) || times.contains(&0) || !(1..=128).contains(&l.ipv6_prefix) {
            return Err("a limit or timing is zero or out of range".into());
        }
        if l.mailbox_ttl_secs <= self.mailbox.hold_ttl_secs {
            return Err("mailbox_ttl_secs must be greater than hold_ttl_secs".into());
        }
        let params = hf_proto::relay::PowParams {
            memory_kib: self.pow.memory_kib,
            iterations: self.pow.iterations,
            bits: self.pow.bits,
            ext: hf_proto::common::Ext::default(),
        };
        if !hf_crypto::pow::within_caps(&params) || self.pow.bits == 0 {
            return Err("[pow] is outside the caps of §8.5, or bits is 0".into());
        }
        Ok(())
    }
}

fn set(table: &mut toml::Table, path: &[String], value: toml::Value) {
    match path {
        [] => {}
        [last] => _ = table.insert(last.clone(), value),
        [head, rest @ ..] => {
            let entry = table
                .entry(head.clone())
                .or_insert_with(|| toml::Value::Table(toml::Table::new()));
            if let toml::Value::Table(t) = entry {
                set(t, rest, value);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A phone that wakes on a poor network is slow to send its hello: at 10 s it was refused.
    #[test]
    fn a_slow_phone_has_a_minute_to_say_hello() {
        assert_eq!(Config::default().timing.hello_secs, 60);
    }
}
