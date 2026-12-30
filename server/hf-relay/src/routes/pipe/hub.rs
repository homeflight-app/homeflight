//! Where the two halves of a pipe meet (§8.6): whichever of `PUT` and `GET` comes first leaves a waiter in
//! RAM and the second one takes it. Nothing here holds object bytes: they flow through a bounded channel.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use axum::body::Bytes;
use hf_proto::Error;
use hf_proto::common::{Hash32, Id16};
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

use super::PIECE;
use crate::quota::Payer;

mod offers;

/// A piece of the object, or the failure that cut it short.
pub type Chunk = Result<Bytes, std::io::Error>;
/// `(mailbox, transfer, n)`.
pub type Key = (Id16, Id16, u64);

/// What a `GET` gives the `PUT` it takes: where to write, and who pays for the `GET`.
pub type Accept = (mpsc::Sender<Chunk>, Payer);

/// A `PUT` waiting for its `GET`.
pub struct PutWait {
    id: u64,
    /// The `Content-Length` of the `PUT`.
    pub length: u64,
    /// The hash of the send token it was admitted with.
    token: Hash32,
    /// The newest live connection it was offered to; 0 for none.
    offered: u64,
    /// Gives the `PUT` the sending end of the channel the `GET` reads from.
    pub accept: oneshot::Sender<Accept>,
}

/// A `GET` waiting for its `PUT`.
pub struct GetWait {
    id: u64,
    /// `HF-Token-Hash` of the request, if any (§8.6 rule 1).
    pub token_hash: Option<Hash32>,
    /// Who pays unless the `PUT` carries its own credential.
    pub payer: Payer,
    /// Where the `PUT` writes.
    pub tx: mpsc::Sender<Chunk>,
    /// Tells the `GET` the length of the object.
    pub length: oneshot::Sender<u64>,
}

impl GetWait {
    /// A waiter with the id the hub gave it.
    #[must_use]
    pub fn new(
        id: u64,
        token_hash: Option<Hash32>,
        payer: Payer,
        tx: mpsc::Sender<Chunk>,
        length: oneshot::Sender<u64>,
    ) -> GetWait {
        GetWait {
            id,
            token_hash,
            payer,
            tx,
            length,
        }
    }
}

enum Waiter {
    Put(PutWait),
    Get(GetWait),
}

/// The waiters, at most `cap` of them.
pub struct Hub {
    waiters: Mutex<HashMap<Key, Waiter>>,
    next: AtomicU64,
    cap: usize,
}

impl Hub {
    /// An empty hub holding at most `cap` waiters.
    #[must_use]
    pub fn new(cap: usize) -> Hub {
        Hub {
            waiters: Mutex::default(),
            next: AtomicU64::new(1),
            cap,
        }
    }

    fn waiters(&self) -> MutexGuard<'_, HashMap<Key, Waiter>> {
        crate::lock(&self.waiters)
    }

    fn id(&self) -> u64 {
        self.next.fetch_add(1, Ordering::Relaxed)
    }

    /// The token hash and payer of the `GET` waiting for `key`, if one is.
    #[must_use]
    pub fn waiting_get(&self, key: &Key) -> Option<(Option<Hash32>, Payer)> {
        match self.waiters().get(key) {
            Some(Waiter::Get(g)) => Some((g.token_hash, g.payer.clone())),
            _ => None,
        }
    }

    /// The `PUT` arrives with `length` bytes: it takes the `GET` waiting for `key`, or waits for one. A
    /// `PUT` already waiting for the same key is replaced (its request ends with `not-connected`).
    ///
    /// # Errors
    /// `RateLimited` when the hub is full.
    pub fn arrive_put(
        &self,
        key: Key,
        length: u64,
        token: Hash32,
    ) -> Result<PutArrival<'_>, Error> {
        let mut w = self.waiters();
        if matches!(w.get(&key), Some(Waiter::Get(_)))
            && let Some(Waiter::Get(g)) = w.remove(&key)
        {
            return Ok(PutArrival::Get(g));
        }
        if w.len() >= self.cap && !w.contains_key(&key) {
            return Err(Error::RateLimited);
        }
        let (accept, rx) = oneshot::channel();
        let id = self.id();
        let put = PutWait {
            id,
            length,
            token,
            offered: 0,
            accept,
        };
        w.insert(key, Waiter::Put(put));
        Ok(PutArrival::Waiting(self.guard(key, id), rx))
    }

    /// The `GET` arrives: it takes the `PUT` waiting for `key`, or waits itself with `wait`.
    ///
    /// # Errors
    /// `RateLimited` when the hub is full.
    pub fn arrive_get(
        &self,
        key: Key,
        wait: impl FnOnce(u64) -> GetWait,
    ) -> Result<Arrival<'_>, Error> {
        let mut w = self.waiters();
        if matches!(w.get(&key), Some(Waiter::Put(_)))
            && let Some(Waiter::Put(p)) = w.remove(&key)
        {
            return Ok(Arrival::Put(p));
        }
        if w.len() >= self.cap && !w.contains_key(&key) {
            return Err(Error::RateLimited);
        }
        let id = self.id();
        w.insert(key, Waiter::Get(wait(id)));
        Ok(Arrival::Waiting(self.guard(key, id)))
    }

    fn guard(&self, key: Key, id: u64) -> Waiting<'_> {
        Waiting { hub: self, key, id }
    }

    /// Removes the waiter `id` of `key`, if it is still there.
    fn cancel(&self, key: &Key, id: u64) {
        let mut w = self.waiters();
        let same = match w.get(key) {
            Some(Waiter::Put(p)) => p.id == id,
            Some(Waiter::Get(g)) => g.id == id,
            None => false,
        };
        if same {
            w.remove(key);
        }
    }

    /// Waiters in the hub.
    #[must_use]
    pub fn len(&self) -> usize {
        self.waiters().len()
    }

    /// Whether no one waits.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// A waiter left in the hub. Dropping it removes the waiter if no one took it, on every path: a timeout, an
/// error, or a client that hung up and dropped the handler.
pub struct Waiting<'a> {
    hub: &'a Hub,
    key: Key,
    id: u64,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.hub.cancel(&self.key, self.id);
    }
}

/// What a `GET` found.
pub enum Arrival<'a> {
    /// A `PUT` was waiting.
    Put(PutWait),
    /// It left a waiter.
    Waiting(Waiting<'a>),
}

/// What a `PUT` found.
pub enum PutArrival<'a> {
    /// A `GET` was waiting.
    Get(GetWait),
    /// It left a waiter; the `GET` answers on the receiver.
    Waiting(Waiting<'a>, oneshot::Receiver<Accept>),
}

const NANOS_PER_SEC: u128 = 1_000_000_000;

struct Bucket {
    rate: u64,
    capacity: u128,
    tokens: u128,
    last: Instant,
}

impl Bucket {
    fn new(rate: u64) -> Bucket {
        let capacity = u128::from(rate.max(PIECE as u64));
        Bucket {
            rate,
            capacity,
            tokens: 0,
            last: Instant::now(),
        }
    }

    /// Takes `n` bytes, or says how long to wait before taking them.
    fn take(&mut self, n: u128, now: Instant) -> Option<Duration> {
        let elapsed = now.saturating_duration_since(self.last).as_nanos();
        let rate = u128::from(self.rate);
        let added = elapsed.saturating_mul(rate) / NANOS_PER_SEC;
        self.tokens = (self.tokens + added).min(self.capacity);
        self.last = now;
        if self.tokens >= n {
            self.tokens -= n;
            return None;
        }
        let deficit = n - self.tokens;
        let nanos = deficit.saturating_mul(NANOS_PER_SEC).div_ceil(rate);
        Some(Duration::from_nanos(
            u64::try_from(nanos).unwrap_or(u64::MAX),
        ))
    }
}

/// Token buckets of pipe bytes, one per send token hash, capped at `bytes_per_second`; 0 is no cap.
pub struct PipeRates {
    cap: u64,
    buckets: Mutex<HashMap<Hash32, Arc<Mutex<Bucket>>>>,
}

impl PipeRates {
    /// Buckets capped at `bytes_per_second`; 0 is no cap.
    #[must_use]
    pub fn new(bytes_per_second: u64) -> PipeRates {
        PipeRates {
            cap: bytes_per_second,
            buckets: Mutex::default(),
        }
    }

    /// The bucket of `token`, created when none holds it. The guard forgets it when the last `PUT` ends.
    #[must_use]
    pub fn guard(&self, token: Hash32) -> RateGuard<'_> {
        let bucket = (self.cap > 0).then(|| {
            let mut buckets = crate::lock(&self.buckets);
            buckets
                .entry(token)
                .or_insert_with(|| Arc::new(Mutex::new(Bucket::new(self.cap))))
                .clone()
        });
        RateGuard {
            rates: self,
            token,
            bucket,
        }
    }
}

/// A `PUT`'s hold on its token's bucket; dropping the last one forgets the bucket.
pub struct RateGuard<'a> {
    rates: &'a PipeRates,
    token: Hash32,
    bucket: Option<Arc<Mutex<Bucket>>>,
}

impl RateGuard<'_> {
    /// Waits until `bytes` may be forwarded under the cap.
    pub async fn take(&self, bytes: u64) {
        let Some(bucket) = &self.bucket else {
            return;
        };
        let n = u128::from(bytes);
        loop {
            let wait = {
                let mut b = crate::lock(bucket);
                b.take(n, Instant::now())
            };
            match wait {
                Some(wait) => tokio::time::sleep(wait).await,
                None => return,
            }
        }
    }
}

impl Drop for RateGuard<'_> {
    fn drop(&mut self) {
        let Some(bucket) = &self.bucket else {
            return;
        };
        let mut buckets = crate::lock(&self.rates.buckets);
        if Arc::strong_count(bucket) == 2 {
            buckets.remove(&self.token);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cap below one piece still moves 128 KiB at the cap rate: 16384 B/s takes about 8 s.
    #[test]
    fn a_cap_below_one_piece_does_not_stall() {
        let mut bucket = Bucket::new(16 * 1024);
        let mut now = Instant::now();
        let mut waited = Duration::ZERO;
        let mut taken = 0;
        let piece = super::super::PIECE as u128;
        while taken < 2 {
            match bucket.take(piece, now) {
                Some(wait) => {
                    waited += wait;
                    assert!(
                        waited <= Duration::from_secs(9),
                        "a piece never fit: waited {waited:?}"
                    );
                    now += wait;
                }
                None => taken += 1,
            }
        }
        assert!(waited >= Duration::from_secs(7), "{waited:?}");
    }
}
