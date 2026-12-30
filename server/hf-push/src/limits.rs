//! Push rate limits (§11.3 rule 2), in RAM, keyed by a hash of the canonical push token so that no token is
//! kept. Every table is capped: when one is full, the least recently used key is evicted for a new one, so a
//! flood of made-up tokens forgets its own keys first and an honest token not seen before gets its full
//! allowance. §11.3 rule 2 has three outcomes: accepted: counted; token rejected by the provider (APNs
//! 400/410; FCM 404, or 400 with an `INVALID_ARGUMENT` error body naming the token): counted, with back-off;
//! any other failure: place given back, with back-off. A push that could get no credential gives its place
//! back without a back-off. The back-off is 10 s doubling to 10 minutes.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Mutex, MutexGuard, PoisonError};

use hf_proto::common::Id16;
use hf_proto::push::PushOutcome;

const WINDOW: u32 = 3600;
/// Pushes per hour per relation (per token for a self token).
pub const PER_RELATION: usize = 20;
/// Pushes per hour per push token.
pub const PER_TOKEN: usize = 60;
const BACKOFF_FIRST: u32 = 10;
const BACKOFF_MAX: u32 = 600;
/// Eviction looks at no more than this many oldest keys, so it stays bounded under a flood.
const EVICTION_SCAN: usize = 64;

#[cfg(test)]
thread_local! {
    static INDEX_STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

struct Entry<V> {
    value: V,
    used: u32,
}

struct Table<V> {
    map: HashMap<[u8; 16], Entry<V>>,
    /// Last use of every key, so eviction finds the oldest without scanning the map.
    index: BTreeSet<(u32, [u8; 16])>,
    /// The value a new key starts with.
    empty: V,
    cap: usize,
    /// Drops from the value what no longer counts; whether anything is left.
    alive: fn(&mut V, u32) -> bool,
    limiting: fn(&V, u32) -> bool,
}

impl<V: Copy> Table<V> {
    fn new(
        empty: V,
        cap: usize,
        alive: fn(&mut V, u32) -> bool,
        limiting: fn(&V, u32) -> bool,
    ) -> Self {
        Table {
            map: HashMap::new(),
            index: BTreeSet::new(),
            empty,
            cap,
            alive,
            limiting,
        }
    }

    /// Marks `key` as used at `now`, keeping the index in sync.
    fn touch(&mut self, key: [u8; 16], now: u32) {
        if let Some(e) = self.map.get_mut(&key) {
            let old = e.used;
            e.used = now;
            self.index.remove(&(old, key));
            self.index.insert((now, key));
        }
    }

    /// Deletes what no longer counts.
    fn sweep(&mut self, now: u32) {
        let alive = self.alive;
        self.map.retain(|_, e| alive(&mut e.value, now));
        let map = &self.map;
        self.index.retain(|&(_, k)| map.contains_key(&k));
    }

    /// The least recently used entry that is not currently limiting, among the oldest
    /// [`EVICTION_SCAN`] keys. A limiting key it passes is moved to the newest end of the index, its value
    /// untouched, so later searches do not walk over it again.
    fn victim(&mut self, now: u32) -> Option<(u32, [u8; 16])> {
        let limiting = self.limiting;
        let mut skipped = [[0u8; 16]; EVICTION_SCAN];
        let mut count = 0;
        let mut found = None;
        for _ in 0..EVICTION_SCAN {
            #[cfg(test)]
            INDEX_STEPS.with(|c| c.set(c.get() + 1));
            let Some(&oldest) = self.index.first() else {
                break;
            };
            let (_, k) = oldest;
            if self.map.get(&k).is_some_and(|e| !limiting(&e.value, now)) {
                found = Some(oldest);
                break;
            }
            self.index.remove(&oldest);
            skipped[count] = k;
            count += 1;
        }
        for k in &skipped[..count] {
            self.index.insert((now, *k));
            if let Some(e) = self.map.get_mut(k) {
                e.used = now;
            }
        }
        found
    }

    /// The slot of `key`, made when there is room; a full table evicts a least recently used key that is not limiting. `None` when none of the oldest
    /// [`EVICTION_SCAN`] keys can be evicted.
    fn slot(&mut self, key: [u8; 16], now: u32) -> Option<&mut V> {
        if self.map.contains_key(&key) {
            self.touch(key, now);
            return self.get(key);
        }
        if self.map.len() >= self.cap {
            let (_, old) = self.victim(now)?;
            self.remove(old);
        }
        let (value, used) = (self.empty, now);
        self.map.insert(key, Entry { value, used });
        self.index.insert((now, key));
        self.get(key)
    }

    fn get(&mut self, key: [u8; 16]) -> Option<&mut V> {
        self.map.get_mut(&key).map(|e| &mut e.value)
    }

    fn remove(&mut self, key: [u8; 16]) {
        if let Some(e) = self.map.remove(&key) {
            self.index.remove(&(e.used, key));
        }
    }
}

/// The pushes of the last hour of one key, each in two bytes: seconds after `base`, plus one; 0 is a free
/// place.
#[derive(Clone, Copy)]
struct Times<const N: usize> {
    base: u32,
    at: [u16; N],
}

impl<const N: usize> Times<N> {
    const EMPTY: Self = Times {
        base: 0,
        at: [0; N],
    };

    /// `now` as it is kept; `None` when it is too far from `base`.
    fn place(&self, now: u32) -> Option<u16> {
        u16::try_from(now.saturating_sub(self.base).saturating_add(1)).ok()
    }

    fn counts(&self, at: u16, now: u32) -> bool {
        at != 0 && (self.base + u32::from(at) - 1).saturating_add(WINDOW) > now
    }

    fn live(&self, now: u32) -> usize {
        self.at.iter().filter(|&&t| self.counts(t, now)).count()
    }

    /// Counts a push at `now` in the oldest place.
    fn take(&mut self, now: u32) {
        if self.place(now).is_none() {
            // What still counts is less than a window old.
            let old = *self;
            self.base = now.saturating_sub(WINDOW);
            self.at = old.at.map(|t| {
                let kept = old.counts(t, now).then(|| old.base + u32::from(t) - 1);
                kept.and_then(|kept| self.place(kept)).unwrap_or(0)
            });
        }
        if let (Some(place), Some(oldest)) = (self.place(now), self.at.iter_mut().min()) {
            *oldest = place;
        }
    }

    /// Frees the place of a push counted at `at`.
    fn give_back(&mut self, at: u32) {
        let place = self.place(at);
        if let Some(x) = self.at.iter_mut().find(|x| Some(**x) == place) {
            *x = 0;
        }
    }
}

fn alive_times<const N: usize>(t: &mut Times<N>, now: u32) -> bool {
    t.at = t.at.map(|at| if t.counts(at, now) { at } else { 0 });
    t.live(now) > 0
}

/// `(failures in a row, refused until)`.
type Backoff = (u32, u32);

struct Inner {
    relation: Table<Times<PER_RELATION>>,
    token: Table<Times<PER_TOKEN>>,
    backoff: Table<Backoff>,
}

/// A push counted before it is sent; see [`Limiter::failed`].
pub struct Reservation {
    relation: [u8; 16],
    token: [u8; 16],
    backoff: [u8; 16],
    at: u32,
}

/// Pushes per hour: [`PER_RELATION`] per `(service, push token, relation)` (per `(service, push token)`
/// for a self token), and [`PER_TOKEN`] per `(service, push token)` for all tokens together.
pub struct Limiter(Mutex<Inner>);

fn key(kind: u8, service: u64, token: &[u8], relation: Option<&Id16>) -> [u8; 16] {
    let mut h = blake3::Hasher::new();
    h.update(&[kind]);
    h.update(&service.to_be_bytes());
    h.update(&(token.len() as u64).to_be_bytes());
    h.update(token);
    if let Some(r) = relation {
        h.update(r);
    }
    let mut out = [0; 16];
    out.copy_from_slice(&h.finalize().as_bytes()[..16]);
    out
}

fn seconds(now: u64) -> u32 {
    u32::try_from(now).unwrap_or(u32::MAX)
}

impl Limiter {
    /// A limiter whose tables hold at most `cap` keys each.
    #[must_use]
    pub fn new(cap: usize) -> Self {
        Limiter(Mutex::new(Inner {
            relation: Table::new(
                Times::EMPTY,
                cap,
                alive_times,
                |t: &Times<PER_RELATION>, now| t.live(now) >= PER_RELATION,
            ),
            token: Table::new(
                Times::EMPTY,
                cap,
                alive_times,
                |t: &Times<PER_TOKEN>, now| t.live(now) >= PER_TOKEN,
            ),
            backoff: Table::new(
                (0, 0),
                cap,
                // Counted from the end of the longest back-off, so that no failure is kept over an hour.
                |b, now| b.1.saturating_add(WINDOW - BACKOFF_MAX) > now,
                |b: &Backoff, now| b.1 > now,
            ),
        }))
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Counts one push of the canonical `token` at `now`, or refuses it: outcome 3 over a limit, outcome 5
    /// while the token is in back-off. A refused push is not counted.
    ///
    /// # Errors
    /// The outcome to answer.
    pub fn reserve(
        &self,
        service: u64,
        token: &[u8],
        relation: Option<&Id16>,
        now: u64,
    ) -> Result<Reservation, PushOutcome> {
        let at = seconds(now).max(1);
        let mut g = self.inner();
        let backoff = key(3, service, token, None);
        g.backoff.touch(backoff, at);
        if g.backoff.get(backoff).is_some_and(|b| b.1 > at) {
            return Err(PushOutcome::ProviderError);
        }
        let (relation, token) = (
            key(1, service, token, relation),
            key(2, service, token, None),
        );
        let Inner {
            relation: relations,
            token: tokens,
            ..
        } = &mut *g;
        let of_relation = relations
            .slot(relation, at)
            .ok_or(PushOutcome::RateLimited)?;
        let of_token = tokens.slot(token, at).ok_or(PushOutcome::RateLimited)?;
        if of_relation.live(at) >= PER_RELATION || of_token.live(at) >= PER_TOKEN {
            return Err(PushOutcome::RateLimited);
        }
        of_relation.take(at);
        of_token.take(at);
        Ok(Reservation {
            relation,
            token,
            backoff,
            at,
        })
    }

    /// The push went out: the token leaves back-off.
    pub fn sent(&self, r: &Reservation) {
        self.inner().backoff.remove(r.backoff);
    }

    /// The provider failed or could not be reached: its slots are given back and the token's back-off
    /// grows.
    pub fn failed(&self, r: &Reservation) {
        self.rejected(r);
        self.unavailable(r);
    }

    /// No credential could be had and no request reached the provider: its slots are given back, without
    /// a back-off for the token.
    pub fn unavailable(&self, r: &Reservation) {
        let mut g = self.inner();
        if let Some(t) = g.relation.get(r.relation) {
            t.give_back(r.at);
        }
        if let Some(t) = g.token.get(r.token) {
            t.give_back(r.at);
        }
    }

    /// The provider rejected the token: its slots stay counted and the token's back-off grows.
    pub fn rejected(&self, r: &Reservation) {
        if let Some(b) = self.inner().backoff.slot(r.backoff, r.at) {
            let wait = BACKOFF_FIRST
                .saturating_mul(1 << b.0.min(6))
                .min(BACKOFF_MAX);
            *b = (b.0.saturating_add(1), r.at.saturating_add(wait));
        }
    }

    /// Deletes what no longer counts at `now`: nothing of a token is kept for more than [`WINDOW`] after its
    /// last push.
    pub fn sweep(&self, now: u64) {
        let (mut g, now) = (self.inner(), seconds(now));
        g.relation.sweep(now);
        g.token.sweep(now);
        g.backoff.sweep(now);
    }

    /// Keys held in all tables.
    pub fn len(&self) -> usize {
        let g = self.inner();
        g.relation.map.len() + g.token.map.len() + g.backoff.map.len()
    }

    /// Whether no key is held.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
#[path = "limits_tests.rs"]
mod tests;
