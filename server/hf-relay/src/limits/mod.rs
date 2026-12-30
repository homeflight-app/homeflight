//! Rate limits in RAM (§8.15): per IP (keyed by a hash with a daily salt, so no IP is stored), per
//! registration and per mailbox. IPv6 addresses count by prefix. Every table is capped; when one is full, a
//! new IP key falls back to its wider prefix (/48, then /32; for IPv4 /24, then /16) and only then to 256 shared
//! buckets, so a flood slows its own neighbourhood and keys already held keep their allowance.

mod keyed;

use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hf_proto::Error;
use hf_proto::common::Id16;

use self::keyed::Keyed;
use crate::config::Limits as Config;

const DAY: u64 = 24 * 3600;
const SECOND: Duration = Duration::from_secs(1);
const HOUR: Duration = Duration::from_hours(1);
/// A subscriber (an IPv6 /48, an IPv4 address) may pair this many times what one prefix may.
const PAIR_SUBSCRIBER: u32 = 4;

/// An IPv4 address holds this many times the connections of an IPv6 prefix: the phones of a carrier, and
/// everyone in an office, share one.
const SHARED_CONNECTIONS: usize = 4;

/// The keys of one address: its prefix, the two wider prefixes, a shared overflow bucket.
type IpKeys = [[u8; 16]; 4];

/// What each prefix holds open.
type Held = Arc<Mutex<HashMap<[u8; 16], usize>>>;

/// The rate limiters of the relay.
pub struct Limits {
    ip: Keyed<[u8; 16]>,
    registration: Keyed<[u8; 16]>,
    pair: Keyed<[u8; 16]>,
    pair_invite: Keyed<[u8; 16]>,
    pair_invite_subscriber: Keyed<[u8; 16]>,
    pair_failed: Keyed<[u8; 16]>,
    pair_subscriber: Keyed<[u8; 16]>,
    connections: Held,
    pipes: Held,
    mailbox: Keyed<Id16>,
    owner: Keyed<Id16>,
    salt: Mutex<(u64, [u8; 32])>,
    prefix: u8,
    per_prefix: usize,
    pipes_per_prefix: usize,
}

/// An open connection or pipe counted against its IP prefix; released on drop.
pub struct ConnectionGuard {
    table: Held,
    key: [u8; 16],
}

impl ConnectionGuard {
    /// One more of `key`, unless it holds `most`.
    fn open(table: &Held, key: [u8; 16], most: usize) -> Result<ConnectionGuard, Error> {
        let mut t = crate::lock(table);
        let n = t.entry(key).or_insert(0);
        if *n >= most {
            return Err(Error::RateLimited);
        }
        *n += 1;
        Ok(ConnectionGuard {
            table: table.clone(),
            key,
        })
    }
}

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        let mut t = crate::lock(&self.table);
        if let Some(n) = t.get_mut(&self.key) {
            *n -= 1;
            if *n == 0 {
                t.remove(&self.key);
            }
        }
    }
}

impl Limits {
    /// Limiters with the rates of `config`.
    #[must_use]
    pub fn new(config: &Config) -> Limits {
        let cap = config.max_tracked;
        let per_ip = |n: u32, period, burst| Keyed::new(period, n, burst, cap, 4);
        let hourly = |n: u32| per_ip(n, HOUR, n);
        let pair_wide = config.pair_per_ip_hour.saturating_mul(PAIR_SUBSCRIBER);
        let invite_wide = config
            .pair_invite_per_ip_hour
            .saturating_mul(PAIR_SUBSCRIBER);
        let mailbox = config.mailbox_per_second;
        let per_mailbox = || Keyed::new(SECOND, mailbox, mailbox.saturating_mul(5), cap, 2);
        Limits {
            ip: per_ip(
                config.ip_per_second,
                SECOND,
                config.ip_per_second.saturating_mul(10),
            ),
            registration: hourly(config.registrations_per_ip_hour),
            pair: hourly(config.pair_per_ip_hour),
            pair_invite: hourly(config.pair_invite_per_ip_hour),
            pair_invite_subscriber: Keyed::new(HOUR, invite_wide, invite_wide, cap, 3),
            pair_failed: hourly(config.pair_per_ip_hour),
            pair_subscriber: Keyed::new(HOUR, pair_wide, pair_wide, cap, 3),
            connections: Arc::default(),
            pipes: Arc::default(),
            mailbox: per_mailbox(),
            owner: per_mailbox(),
            salt: Mutex::new((0, [0; 32])),
            prefix: config.ipv6_prefix,
            per_prefix: config.connections_per_ip,
            pipes_per_prefix: config.max_pipes.div_ceil(4),
        }
    }

    fn salt(&self, now: u64) -> Result<[u8; 32], Error> {
        let mut salt = crate::lock(&self.salt);
        let day = now / DAY;
        if salt.0 != day || salt.1 == [0; 32] {
            *salt = (
                day,
                hf_crypto::random::bytes().map_err(|_| Error::Internal)?,
            );
        }
        Ok(salt.1)
    }

    /// The keys of `ip` today, narrowest first.
    fn ip_keys(&self, ip: IpAddr, now: u64) -> Result<IpKeys, Error> {
        let salt = self.salt(now)?;
        let (addr, bits) = match ip.to_canonical() {
            IpAddr::V4(a) => (a.to_ipv6_mapped(), [128, 120, 112]),
            IpAddr::V6(a) => (a, [self.prefix, 48, 32]),
        };
        let key = |level: u8, bits: u8| {
            let mut input = [level; 17];
            input[1..].copy_from_slice(&mask(addr, bits).octets());
            let mut key = [0; 16];
            key.copy_from_slice(&blake3::keyed_hash(&salt, &input).as_bytes()[..16]);
            key
        };
        let narrow = key(0, bits[0]);
        Ok([narrow, key(1, bits[1]), key(2, bits[2]), overflow(&narrow)])
    }

    fn ip_key(&self, ip: IpAddr, now: u64) -> Result<[u8; 16], Error> {
        Ok(self.ip_keys(ip, now)?[0])
    }

    /// Counts a request of `ip`.
    ///
    /// # Errors
    /// `RateLimited` over the rate or when the table is full.
    pub fn check_ip(&self, ip: IpAddr, now: u64) -> Result<(), Error> {
        self.ip.check(&self.ip_keys(ip, now)?)
    }

    /// The keyed hash of the IP prefix of `ip` for today: what tables of per-IP counts hold (§8.15 rule 1).
    ///
    /// # Errors
    /// `Internal` without randomness.
    pub fn ip_tag(&self, ip: IpAddr, now: u64) -> Result<[u8; 16], Error> {
        self.ip_key(ip, now)
    }

    /// As [`Limits::ip_tag`], of the subscriber of `ip`: its IPv6 /48, or its IPv4 address.
    ///
    /// # Errors
    /// `Internal` without randomness.
    pub fn subscriber_tag(&self, ip: IpAddr, now: u64) -> Result<[u8; 16], Error> {
        Ok(subscriber(ip, &self.ip_keys(ip, now)?))
    }

    /// Counts an allocation or a join of a pairing channel by `ip` (§9.3 rule 3): against its prefix, then
    /// against its subscriber (an IPv6 /48, an IPv4 address) with a larger allowance.
    ///
    /// # Errors
    /// `RateLimited` over either rate or when the tables are full.
    pub fn check_pair(&self, ip: IpAddr, now: u64) -> Result<(), Error> {
        let keys = self.ip_keys(ip, now)?;
        self.pair.check(&keys)?;
        self.pair_subscriber
            .check(&[subscriber(ip, &keys), keys[2], keys[3]])
    }

    /// Counts a join of an invitation channel by `ip`: its own allowance beside the codes' (§9.3 rule 3).
    ///
    /// # Errors
    /// `RateLimited` over either rate or when the tables are full.
    pub fn check_pair_invite(&self, ip: IpAddr, now: u64) -> Result<(), Error> {
        let keys = self.ip_keys(ip, now)?;
        self.pair_invite.check(&keys)?;
        self.pair_invite_subscriber
            .check(&[subscriber(ip, &keys), keys[2], keys[3]])
    }

    /// Counts a failed join to a code by `ip` against its prefix in its own table, so wrong codes never
    /// spend the allocation or join allowance (§9.3 rule 3).
    ///
    /// # Errors
    /// `RateLimited` over the failed-join rate or when the tables are full.
    pub fn check_pair_failed(&self, ip: IpAddr, now: u64) -> Result<(), Error> {
        self.pair_failed.check(&self.ip_keys(ip, now)?)
    }

    /// Counts a new registration from `ip`.
    ///
    /// # Errors
    /// `RateLimited` over the rate or when the table is full.
    pub fn check_registration(&self, ip: IpAddr, now: u64) -> Result<(), Error> {
        self.registration.check(&self.ip_keys(ip, now)?)
    }

    /// Counts an open live connection of the prefix of `ip` until the guard drops.
    ///
    /// # Errors
    /// `RateLimited` when the prefix already holds its share of connections.
    pub fn open_connection(&self, ip: IpAddr, now: u64) -> Result<ConnectionGuard, Error> {
        let key = self.ip_key(ip, now)?;
        let most = match ip.to_canonical() {
            IpAddr::V4(_) => self.per_prefix.saturating_mul(SHARED_CONNECTIONS),
            IpAddr::V6(_) => self.per_prefix,
        };
        ConnectionGuard::open(&self.connections, key, most)
    }

    /// Counts a pipe whose sender has the tag `prefix` ([`Limits::ip_tag`]) until the guard drops.
    ///
    /// # Errors
    /// `RateLimited` when the prefix already holds its share of [`Config::max_pipes`].
    pub fn open_pipe(&self, prefix: [u8; 16]) -> Result<ConnectionGuard, Error> {
        ConnectionGuard::open(&self.pipes, prefix, self.pipes_per_prefix)
    }

    /// Counts a message or request of `mailbox`.
    ///
    /// # Errors
    /// `RateLimited` over the rate or when the table is full.
    pub fn check_mailbox(&self, mailbox: Id16) -> Result<(), Error> {
        self.mailbox.check(&[mailbox, overflow(&mailbox)])
    }

    /// Counts an owner request of `mailbox` whose signature verified (§8.3). It has its own bucket, so
    /// requests never take from the live connection's allowance.
    ///
    /// # Errors
    /// `RateLimited` over the rate or when the table is full.
    pub fn check_owner(&self, mailbox: Id16) -> Result<(), Error> {
        self.owner.check(&[mailbox, overflow(&mailbox)])
    }

    /// Every limiter by address.
    fn by_ip(&self) -> [&Keyed<[u8; 16]>; 7] {
        [
            &self.ip,
            &self.registration,
            &self.pair,
            &self.pair_invite,
            &self.pair_invite_subscriber,
            &self.pair_failed,
            &self.pair_subscriber,
        ]
    }

    /// Forgets the keys whose limit has recovered.
    pub fn sweep(&self) {
        self.by_ip().iter().for_each(|l| l.sweep());
        self.mailbox.sweep();
        self.owner.sweep();
    }

    /// Keys held by all the limiters.
    #[must_use]
    pub fn tracked(&self) -> usize {
        let by_ip: usize = self.by_ip().iter().map(|l| l.len()).sum();
        by_ip + self.mailbox.len() + self.owner.len()
    }
}

/// The key of the subscriber of `ip` among its `keys`: the /48 of IPv6, the address of IPv4.
fn subscriber(ip: IpAddr, keys: &IpKeys) -> [u8; 16] {
    keys[usize::from(ip.to_canonical().is_ipv6())]
}

/// `addr` with every bit after the first `prefix` zeroed.
fn mask(addr: Ipv6Addr, prefix: u8) -> Ipv6Addr {
    let keep = u128::MAX
        .checked_shl(128 - u32::from(prefix.min(128)))
        .unwrap_or(0);
    Ipv6Addr::from(u128::from(addr) & keep)
}

/// The last resort once every level is full: 256 fixed buckets.
fn overflow(key: &[u8; 16]) -> [u8; 16] {
    let mut out = [0xAA; 16];
    out[0] = key[0];
    out
}

#[cfg(test)]
#[path = "limits_tests.rs"]
mod tests;
