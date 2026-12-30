//! Everything the relay remembers, in RAM: the clock, the registered mailboxes with their live
//! connection and token hashes, and the challenges already used. All of it has a cap and a TTL.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use hf_proto::Error;
use hf_proto::common::{Hash32, Id16, PublicKey};
use hf_proto::limits::TOKEN_HASHES_PER_MAILBOX;
use hf_proto::relay::{LiveToClient, PipeOffer, TokenUpdate};

mod clock;
mod live;
pub use clock::Clock;
use tokio::sync::{Semaphore, mpsc, oneshot};

use crate::config::Config;
use crate::counters::Counters;
use crate::keys::Keys;
use crate::limits::Limits;
use crate::pairs::Pairs;
use crate::places::Places;
use crate::quota::Quotas;
use crate::routes::iroh::{Iroh, nodes::Nodes};
use crate::routes::pipe::hub::{Hub, PipeRates};
use crate::routes::query::Queries;
use crate::routes::wake::Woken;
use crate::store::Store;
use crate::watches::Watches;

/// A challenge is valid for 5 minutes (§8.5 rule 1).
pub const CHALLENGE_LIFE: u64 = 300;

struct Mailbox {
    key: PublicKey,
    last_seen: u64,
    live: Option<(u64, oneshot::Sender<()>)>,
    frames: Option<mpsc::Sender<LiveToClient>>,
    tokens: HashSet<Hash32>,
}

/// The registered mailboxes and challenges used.
#[derive(Default)]
struct Tables {
    mailboxes: HashMap<Id16, Mailbox>,
    used_challenges: HashMap<[u8; 16], u64>,
    /// Token hashes held by all mailboxes, only while connected.
    token_total: usize,
}

/// The shared state of the server.
pub struct State {
    /// The configuration.
    pub config: Config,
    /// The relay clock.
    pub clock: Clock,
    /// Rate limits.
    pub limits: Limits,
    /// Keys and the `capabilities` body.
    pub keys: Keys,
    /// The places for simultaneous connections.
    pub connections: Arc<Places>,
    /// Permits for Argon2id verifications running at once.
    pub pow_permits: Arc<Semaphore>,
    /// Quota counters (§10.5).
    pub quota: Quotas,
    /// Where the halves of a pipe meet (§8.6).
    pub hub: Hub,
    /// Bytes forwarded by path, for the hourly line (§8.15 rule 2).
    pub counters: Counters,
    /// Byte-rate caps on the pipe, one bucket per send token hash (§8.15 rule 1).
    pub pipes: PipeRates,
    /// The places for pairs moving bytes at once.
    pub pipe_places: Arc<Semaphore>,
    /// Watches (§8.7).
    pub watches: Watches,
    /// Mailboxes woken in the last 50 seconds (§8.8).
    pub woken: Woken,
    /// Queries waiting for a device's reply (§8.9).
    pub queries: Queries,
    /// The proven node ids, which iroh's protocol serves.
    pub nodes: Nodes,
    /// Those connected with iroh's protocol; `None` when no iroh relay is announced.
    pub iroh: Option<Iroh>,
    /// The server mailbox (§8.10).
    pub store: Store,
    /// Pairing channels (§9.3).
    pub pairs: Arc<Pairs>,
    /// Requests to `hf-push` in flight.
    pub push_permits: Arc<Semaphore>,
    tables: Mutex<Tables>,
    next_connection: AtomicU64,
}

/// A live connection attached to a mailbox: dropped when another replaces it.
pub struct Attached {
    /// Identifies the connection to `detach`.
    pub id: u64,
    /// Fires when a newer connection replaces this one (§8.4 rule 5).
    pub replaced: oneshot::Receiver<()>,
    /// Frames for this connection to send: `pipe-offer`s (§8.6), queries (§8.9).
    pub frames: mpsc::Receiver<LiveToClient>,
}

impl State {
    /// State for `config` with `clock`.
    ///
    /// # Errors
    /// See [`Keys::new`].
    pub fn new(config: Config, clock: Clock) -> Result<Arc<State>, Error> {
        let keys = Keys::new(&config, clock.now())?;
        Ok(Arc::new(State {
            limits: Limits::new(&config.limits),
            connections: Places::new(config.limits.max_connections),
            pow_permits: Arc::new(Semaphore::new(config.limits.pow_concurrency.max(1))),
            quota: Quotas::new(&config),
            hub: Hub::new(config.limits.max_tracked),
            counters: Counters::default(),
            pipes: PipeRates::new(config.limits.pipe_bytes_per_second),
            pipe_places: Arc::new(Semaphore::new(config.limits.max_pipes)),
            watches: Watches::new(config.limits.watch_max),
            woken: Woken::new(config.limits.max_tracked),
            queries: Queries::default(),
            nodes: Nodes::new(config.limits.max_tracked),
            iroh: Iroh::new(config.iroh_relay.as_deref()),
            store: Store::new(&config.mailbox, config.limits.max_token_hashes),
            pairs: Arc::new(Pairs::new(config.limits.max_pairs)),
            push_permits: Arc::new(Semaphore::new(config.limits.push_concurrency)),
            config,
            clock,
            keys,
            tables: Mutex::default(),
            next_connection: AtomicU64::new(1),
        }))
    }

    fn tables(&self) -> MutexGuard<'_, Tables> {
        crate::lock(&self.tables)
    }

    /// Whether the mailbox is registered in RAM.
    #[must_use]
    pub fn is_registered(&self, id: &Id16) -> bool {
        self.tables().mailboxes.contains_key(id)
    }

    /// Registers a mailbox; a mailbox already registered stays as it is.
    ///
    /// # Errors
    /// `RateLimited` when the table is full of live registrations.
    pub fn register(&self, id: Id16, key: PublicKey) -> Result<(), Error> {
        let now = self.clock.now();
        let max = self.config.limits.max_mailboxes;
        let ttl = self.config.limits.mailbox_ttl_secs;
        let mut t = self.tables();
        if t.mailboxes.contains_key(&id) {
            return Ok(());
        }
        if t.mailboxes.len() >= max {
            // Never the mailbox of someone the server mailbox holds objects for.
            let holders = self.store.holders();
            sweep_mailboxes(&mut t, now, ttl);
            if t.mailboxes.len() >= max {
                // A device evicted here comes back with a proof of work.
                let oldest = t
                    .mailboxes
                    .iter()
                    .filter(|(id, m)| m.live.is_none() && !holders.contains(*id))
                    .min_by_key(|(_, m)| m.last_seen)
                    .map(|(id, _)| *id);
                let evicted = oldest.ok_or(Error::RateLimited)?;
                t.mailboxes.remove(&evicted);
            }
        }
        t.mailboxes.insert(
            id,
            Mailbox {
                key,
                last_seen: now,
                live: None,
                frames: None,
                tokens: HashSet::new(),
            },
        );
        Ok(())
    }

    /// Makes a connection the live one of a registered mailbox, closing the previous one (§8.4 rule 5). The
    /// mailbox's token hashes become `tokens`, the `hello` ones: whatever an earlier connection registered is
    /// forgotten (§8.2 rule 3).
    ///
    /// # Errors
    /// `NotFound` when the mailbox is not registered, `BadRequest` over 4096 hashes, `RateLimited` when the
    /// relay's budget of token hashes is spent.
    pub fn attach(&self, id: &Id16, tokens: &[Hash32]) -> Result<Attached, Error> {
        let conn = self.next_connection.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        let (frame_tx, frames) = mpsc::channel(16);
        let set: HashSet<Hash32> = tokens.iter().copied().collect();
        if set.len() as u64 > TOKEN_HASHES_PER_MAILBOX {
            return Err(Error::BadRequest);
        }
        let budget = self.config.limits.max_token_hashes;
        let mut t = self.tables();
        let t = &mut *t;
        let m = t.mailboxes.get_mut(id).ok_or(Error::NotFound)?;
        if t.token_total - m.tokens.len() + set.len() > budget {
            return Err(Error::RateLimited);
        }
        t.token_total = t.token_total - m.tokens.len() + set.len();
        m.tokens = set;
        if let Some((_, old)) = m.live.replace((conn, tx)) {
            _ = old.send(());
        }
        m.frames = Some(frame_tx);
        m.last_seen = self.clock.now();
        Ok(Attached {
            id: conn,
            replaced: rx,
            frames,
        })
    }

    /// Detaches connection `conn` if it is still the live one, dropping the token hashes it registered. Returns
    /// whether it was: a connection that another replaced must not touch what the new one set.
    pub fn detach(&self, id: &Id16, conn: u64) -> bool {
        let now = self.clock.now();
        let mut t = self.tables();
        let t = &mut *t;
        let Some(m) = t.mailboxes.get_mut(id) else {
            return false;
        };
        m.last_seen = now;
        let live = m.live.as_ref().is_some_and(|(c, _)| *c == conn);
        if live {
            m.live = None;
            m.frames = None;
            t.token_total -= m.tokens.len();
            m.tokens = HashSet::new();
        }
        live
    }

    /// The key a registered mailbox signs with.
    #[must_use]
    pub fn mailbox_key(&self, id: &Id16) -> Option<PublicKey> {
        self.tables().mailboxes.get(id).map(|m| m.key)
    }

    /// Whether `id` is connected and registered `hash` (§8.6 rule 1).
    #[must_use]
    pub fn token_live(&self, id: &Id16, hash: &Hash32) -> bool {
        self.tables()
            .mailboxes
            .get(id)
            .is_some_and(|m| m.live.is_some() && m.tokens.contains(hash))
    }

    /// Whether `id` has a live connection.
    #[must_use]
    pub fn is_live(&self, id: &Id16) -> bool {
        self.tables()
            .mailboxes
            .get(id)
            .is_some_and(|m| m.live.is_some())
    }

    /// Hands a `pipe-offer` to the live connection of `id`; `false` when it is not connected.
    #[must_use]
    pub fn offer(&self, id: &Id16, offer: PipeOffer) -> bool {
        self.push_frame(id, LiveToClient::PipeOffer(offer))
    }

    /// Queues a frame for the live connection of `id`; `false` when it is not connected or its queue is full.
    #[must_use]
    pub fn push_frame(&self, id: &Id16, frame: LiveToClient) -> bool {
        let tx = self
            .tables()
            .mailboxes
            .get(id)
            .and_then(|m| m.frames.clone());
        tx.is_some_and(|tx| tx.try_send(frame).is_ok())
    }

    /// Applies a `tokens` message (§8.4 type 4, rule 7).
    ///
    /// # Errors
    /// `NotFound` for an unknown mailbox, `BadRequest` over 4096 hashes.
    pub fn update_tokens(&self, id: &Id16, update: &TokenUpdate) -> Result<(), Error> {
        let budget = self.config.limits.max_token_hashes;
        let mut t = self.tables();
        let t = &mut *t;
        let m = t.mailboxes.get_mut(id).ok_or(Error::NotFound)?;
        let mut next = m.tokens.clone();
        for h in &update.remove {
            next.remove(h);
        }
        next.extend(update.add.iter().copied());
        if next.len() as u64 > TOKEN_HASHES_PER_MAILBOX {
            return Err(Error::BadRequest);
        }
        if t.token_total - m.tokens.len() + next.len() > budget {
            return Err(Error::RateLimited);
        }
        t.token_total = t.token_total - m.tokens.len() + next.len();
        m.tokens = next;
        Ok(())
    }

    /// Token hashes held for all mailboxes.
    #[must_use]
    pub fn token_total(&self) -> usize {
        self.tables().token_total
    }

    /// Number of token hashes registered by a mailbox.
    #[must_use]
    pub fn token_count(&self, id: &Id16) -> usize {
        self.tables()
            .mailboxes
            .get(id)
            .map_or(0, |m| m.tokens.len())
    }

    /// Whether a challenge was already used by a proof that held.
    #[must_use]
    pub fn challenge_used(&self, nonce: &[u8; 16]) -> bool {
        self.tables().used_challenges.contains_key(nonce)
    }

    /// Marks a challenge as used (§8.5: a solved challenge works once).
    ///
    /// # Errors
    /// `Replay` when it was used, `RateLimited` when the table is full of live entries.
    pub fn use_challenge(&self, nonce: [u8; 16], issued: u64) -> Result<(), Error> {
        let now = self.clock.now();
        let cap = self.config.limits.max_tracked;
        let mut t = self.tables();
        if t.used_challenges.contains_key(&nonce) {
            return Err(Error::Replay);
        }
        if t.used_challenges.len() >= cap {
            t.used_challenges.retain(|_, until| *until > now);
            if t.used_challenges.len() >= cap {
                return Err(Error::RateLimited);
            }
        }
        t.used_challenges.insert(nonce, issued + CHALLENGE_LIFE);
        Ok(())
    }

    /// Forgets what expired: mailboxes without a connection past their TTL, used challenges, limits.
    pub fn sweep(&self) {
        let now = self.clock.now();
        let ttl = self.config.limits.mailbox_ttl_secs;
        let mut t = self.tables();
        sweep_mailboxes(&mut t, now, ttl);
        t.used_challenges.retain(|_, until| *until > now);
        let store_keep: Vec<Id16> = t.mailboxes.keys().copied().collect();
        drop(t);
        self.store.sweep(now, &store_keep);
        self.watches.sweep(now);
        self.woken.sweep(now);
        self.nodes.sweep(now);
        self.pairs.sweep(now);
        self.quota.sweep(now);
        self.limits.sweep();
    }

    /// Sizes of the mailbox table and the challenge table.
    #[must_use]
    pub fn sizes(&self) -> (usize, usize) {
        let t = self.tables();
        (t.mailboxes.len(), t.used_challenges.len())
    }
}

fn sweep_mailboxes(t: &mut Tables, now: u64, ttl: u64) {
    t.mailboxes
        .retain(|_, m| m.live.is_some() || m.last_seen.saturating_add(ttl) > now);
}
