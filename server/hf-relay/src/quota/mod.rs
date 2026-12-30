//! Quotas in RAM (§10.4, §10.5): who pays for a pipe object, how much is left today, and which objects were
//! already charged. Counters reset at 00:00 relay time; charged `(transfer, n)` are remembered 24 hours.

mod charged;

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Mutex, MutexGuard};

use hf_proto::Error;
use hf_proto::common::Id16;
use hf_proto::limits::REPLAY_PIPE_OBJECT;
use hf_proto::relay::{QuotaStatus, QuotaStatusHeader, QuotaTier};

use self::charged::Charged;
use crate::config::Config;

const DAY: u64 = 24 * 3600;
/// An IPv4 address has this many times the quota of a mailbox: the phones of a carrier, and everyone in an
/// office, share one (§10 rule 1). So many has a mailbox to send by iroh's protocol, for all its receivers.
const SHARED: u64 = 10;

/// Over the limit, iroh's protocol still passes this much at a time, for two devices to find a direct way...
const BURST: u64 = 128 * 1024;
/// ...then nothing for these seconds: iroh gives a silent way up after 30, and anything would keep it...
const QUIET: u64 = 90;
/// ...and no more in a day than one part in so many of the limit.
const EXTRA: u64 = 10;

/// A counter of bytes used today.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Bucket {
    /// The free bucket of a mailbox.
    Free(Id16),
    /// The free bucket of a receiver's IPv6 prefix.
    FreeIp([u8; 16]),
    /// The free bucket of a receiver's IPv4 address.
    FreeShared([u8; 16]),
    /// What a mailbox sends by iroh's protocol, whoever it is for.
    Sent(Id16),
}

/// Who pays: the buckets all of which are charged, first the mailbox that receives.
#[derive(Debug, Clone)]
pub struct Payer {
    buckets: Vec<Bucket>,
}

impl Payer {
    /// The free quota of a mailbox.
    #[must_use]
    pub fn free(mailbox: Id16) -> Payer {
        Payer {
            buckets: vec![Bucket::Free(mailbox)],
        }
    }

    /// A free payer that also spends the bucket of the receiver's address `ip`, whose prefix has the tag
    /// `tag` (§10 rule 1).
    #[must_use]
    pub fn with_ip(mut self, ip: IpAddr, tag: [u8; 16]) -> Payer {
        self.buckets.push(match ip.to_canonical() {
            IpAddr::V4(_) => Bucket::FreeShared(tag),
            IpAddr::V6(_) => Bucket::FreeIp(tag),
        });
        self
    }

    /// A payer that also spends what `sender` may send by iroh's protocol (§10 rule 4).
    #[must_use]
    pub fn with_sender(mut self, sender: Id16) -> Payer {
        self.buckets.push(Bucket::Sent(sender));
        self
    }
}

#[derive(Default)]
struct Tables {
    day: u64,
    used: HashMap<Bucket, u64>,
    /// Of each mailbox over its limit, to receive or to send: what has passed of this [`BURST`], and until when
    /// nothing does.
    over: HashMap<Bucket, (u64, u64)>,
    charged: Charged,
    exhausted: u64,
}

/// The free quota counters.
pub struct Quotas {
    free: u64,
    cap: usize,
    tables: Mutex<Tables>,
}

impl Quotas {
    /// Counters for the limits of `config`.
    #[must_use]
    pub fn new(config: &Config) -> Quotas {
        Quotas {
            free: config.limits.free_quota,
            cap: config.limits.max_tracked,
            tables: Mutex::default(),
        }
    }

    fn tables(&self, now: u64) -> MutexGuard<'_, Tables> {
        let mut t = crate::lock(&self.tables);
        if t.day != now / DAY {
            t.day = now / DAY;
            t.used.clear();
            t.over.clear();
        }
        t
    }

    /// The `quota-status` of what `mailbox` pays from when it receives (§8.4 type 11).
    #[must_use]
    pub fn live_status(&self, mailbox: &Id16, now: u64) -> QuotaStatus {
        let s = self.status(&Payer::free(*mailbox), now);
        QuotaStatus {
            tier: s.tier,
            used: self.free.saturating_sub(s.left),
            limit: self.free,
            resets: s.resets,
            ext: hf_proto::common::Ext::default(),
        }
    }

    fn limit(&self, bucket: &Bucket) -> u64 {
        match bucket {
            Bucket::FreeShared(_) | Bucket::Sent(_) => self.free.saturating_mul(SHARED),
            Bucket::Free(_) | Bucket::FreeIp(_) => self.free,
        }
    }

    fn status_in(&self, t: &Tables, payer: &Payer, now: u64) -> QuotaStatusHeader {
        let left = payer
            .buckets
            .iter()
            .map(|b| {
                let limit = self.limit(b);
                limit.saturating_sub(t.used.get(b).copied().unwrap_or(0))
            })
            .min()
            .unwrap_or(self.free);
        QuotaStatusHeader {
            tier: QuotaTier::Free,
            left,
            resets: (now / DAY + 1) * DAY,
        }
    }

    /// What `payer` has left today.
    #[must_use]
    pub fn status(&self, payer: &Payer, now: u64) -> QuotaStatusHeader {
        let t = self.tables(now);
        self.status_in(&t, payer, now)
    }

    /// Whether `payer` can take `bytes` of object `n` of `transfer` (§8.6 rule 3), before any byte moves: a
    /// repeat up to the length charged in the last 24 hours always can. Returns the status.
    ///
    /// # Errors
    /// `QuotaExceeded` (with the status) when a bucket cannot take `bytes`.
    pub fn check(
        &self,
        payer: &Payer,
        transfer: Id16,
        n: u64,
        bytes: u64,
        now: u64,
    ) -> Result<QuotaStatusHeader, (Error, QuotaStatusHeader)> {
        let mut t = self.tables(now);
        self.judge(&mut t, payer, &object(payer, transfer, n), bytes, now)
            .map(|_| self.status_in(&t, payer, now))
    }

    fn judge(
        &self,
        t: &mut Tables,
        payer: &Payer,
        object: &charged::Object,
        bytes: u64,
        now: u64,
    ) -> Result<u64, (Error, QuotaStatusHeader)> {
        let extra = bytes.saturating_sub(t.charged.charged_len(object, now));
        if extra == 0 {
            return Ok(0);
        }
        let status = self.status_in(t, payer, now);
        if status.left < extra {
            t.exhausted += 1;
            return Err((Error::QuotaExceeded, status));
        }
        Ok(extra)
    }

    /// Charges `bytes` of object `n` of `transfer` to every bucket of `payer`, once in 24 hours: a repeat is
    /// charged only above the longest length already charged. Called once the object's bytes start to move;
    /// `prefix` is the sender's IP key, which bounds its share of the table of charged objects. Returns the
    /// status after the charge.
    ///
    /// # Errors
    /// `QuotaExceeded` (with the status) when a bucket cannot take `bytes`.
    pub fn charge(
        &self,
        payer: &Payer,
        (transfer, n, bytes): (Id16, u64, u64),
        prefix: [u8; 16],
        now: u64,
    ) -> Result<QuotaStatusHeader, (Error, QuotaStatusHeader)> {
        let mut t = self.tables(now);
        let object = object(payer, transfer, n);
        let extra = self.judge(&mut t, payer, &object, bytes, now)?;
        if extra > 0 {
            for b in &payer.buckets {
                *t.used.entry(b.clone()).or_insert(0) += extra;
            }
            let caps = (self.cap, (self.cap / 16).max(1));
            t.charged
                .insert(object, prefix, now + REPLAY_PIPE_OBJECT, bytes, caps);
        }
        Ok(self.status_in(&t, payer, now))
    }

    /// Whether `bytes` that iroh's protocol carries go on to `payer`, which they are charged to (§10 rule 4).
    pub fn carry(&self, payer: &Payer, bytes: u64, now: u64) -> bool {
        let t = &mut *self.tables(now);
        let full = |share: u64| {
            payer.buckets.iter().find(|b| {
                let (used, limit) = (t.used.get(b).copied().unwrap_or(0), self.limit(b));
                used + bytes > limit + share * limit / EXTRA
            })
        };
        if let Some(over) = full(0) {
            let extra = full(1).is_none();
            // Of who sends too much, or of the mailbox that receives, whichever of its limits it is.
            let over = match over {
                Bucket::Sent(_) => over,
                _ => &payer.buckets[0],
            };
            let (passed, until) = t.over.entry(over.clone()).or_default();
            if now < *until || !extra {
                return false;
            }
            if *passed + bytes > BURST {
                (*passed, *until) = (0, now + QUIET);
                return false;
            }
            *passed += bytes;
        }
        for b in &payer.buckets {
            *t.used.entry(b.clone()).or_insert(0) += bytes;
        }
        true
    }

    /// Objects remembered as charged.
    #[must_use]
    pub fn charged(&self, now: u64) -> usize {
        self.tables(now).charged.len()
    }

    /// Times the free bucket ran dry, in the existing `[free, paid]` metrics shape; the second entry is zero.
    #[must_use]
    pub fn exhausted(&self, now: u64) -> [u64; 2] {
        [self.tables(now).exhausted, 0]
    }

    /// Forgets charged objects older than 24 hours.
    pub fn sweep(&self, now: u64) {
        self.tables(now).charged.sweep(now);
    }
}

fn object(payer: &Payer, transfer: Id16, n: u64) -> charged::Object {
    (payer.buckets[0].clone(), transfer, n)
}
