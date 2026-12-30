//! Watches in RAM (§8.7): who asked to be woken when a mailbox comes back, bounded in total, per token hash
//! per source IP and per subscriber.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};

use hf_proto::Error;
use hf_proto::common::{Hash32, Id16};
use hf_proto::push::{PushRequest, WakeToken};

/// Watches per token hash and per IPv6 prefix (§8.7 rule 5).
const PER_HASH: usize = 16;
const PER_IP: usize = 64;
/// Watches per IPv6 /48, as many times those of one prefix as when pairing.
const PER_SUBSCRIBER: usize = 4 * PER_IP;
/// Watches per IPv4 address, which many may share (§10 rule 1); nothing in a watch proves whose it is.
const PER_SHARED: usize = 10 * PER_IP;
/// A watch that failed is tried again at most this often (§8.7 rule 3).
const RETRY: u64 = 600;
/// A pair watch fires at most this many times in its life (§9.2 rule 6).
const MAX_PAIR_FIRES: u8 = 3;

struct Watch {
    mailbox: Id16,
    hash: Hash32,
    /// The invite nameplate of a pair watch (§9.2 rule 6); `None` for a mailbox watch.
    nameplate: Option<String>,
    token: WakeToken,
    notice: Option<Vec<u8>>,
    expires: u64,
    ip: [u8; 16],
    subscriber: [u8; 16],
    last_try: Option<u64>,
    /// How many times a pair watch has fired.
    fires: u8,
}

#[derive(Default)]
struct Tables {
    by_id: HashMap<Id16, Watch>,
    by_key: HashMap<(Id16, Hash32), Vec<Id16>>,
    /// Pair watch ids by invite nameplate: at most one each (§9.2 rule 6).
    by_pair: HashMap<String, Id16>,
    /// Watch ids of each source IP, oldest first.
    per_ip: HashMap<[u8; 16], Vec<Id16>>,
    /// Watch ids of each subscriber, oldest first.
    per_subscriber: HashMap<[u8; 16], Vec<Id16>>,
}

/// Forgets watch `id` of `key`.
fn forget(table: &mut HashMap<[u8; 16], Vec<Id16>>, key: &[u8; 16], id: &Id16) {
    if let Some(ids) = table.get_mut(key) {
        ids.retain(|i| i != id);
        if ids.is_empty() {
            table.remove(key);
        }
    }
}

impl Tables {
    fn remove(&mut self, id: &Id16) {
        let Some(w) = self.by_id.remove(id) else {
            return;
        };
        if let Some(nameplate) = &w.nameplate {
            if self.by_pair.get(nameplate) == Some(id) {
                self.by_pair.remove(nameplate);
            }
        } else if let Some(ids) = self.by_key.get_mut(&(w.mailbox, w.hash)) {
            ids.retain(|i| i != id);
            if ids.is_empty() {
                self.by_key.remove(&(w.mailbox, w.hash));
            }
        }
        forget(&mut self.per_ip, &w.ip, id);
        forget(&mut self.per_subscriber, &w.subscriber, id);
    }

    /// Checks that a watch of `ip` and `subscriber` fits beside those they hold, but for `replaced`.
    fn fits(
        &self,
        ip: &[u8; 16],
        subscriber: &[u8; 16],
        replaced: Option<&Id16>,
    ) -> Result<(), Error> {
        let held = |table: &HashMap<_, Vec<Id16>>, key| {
            let ids = table.get(key).into_iter().flatten();
            ids.filter(|i| Some(*i) != replaced).count()
        };
        // An IPv4 address is its own subscriber.
        let (narrow, wide) = if ip == subscriber {
            (PER_SHARED, PER_SHARED)
        } else {
            (PER_IP, PER_SUBSCRIBER)
        };
        let fits = held(&self.per_ip, ip) < narrow && held(&self.per_subscriber, subscriber) < wide;
        fits.then_some(()).ok_or(Error::RateLimited)
    }

    /// Frees one place for a watch of `subscriber`: the oldest watch of the one holding the most, never its
    /// own. Counted by subscriber, or one with a watch from each of its prefixes would push out the others'.
    fn make_room(&mut self, subscriber: &[u8; 16]) -> Result<(), Error> {
        let (biggest, ids) = self
            .per_subscriber
            .iter()
            .max_by_key(|(_, ids)| ids.len())
            .ok_or(Error::RateLimited)?;
        if biggest == subscriber {
            return Err(Error::RateLimited);
        }
        let oldest = ids.first().copied().ok_or(Error::RateLimited)?;
        self.remove(&oldest);
        Ok(())
    }
}

/// What a new watch is made of.
pub struct NewWatch {
    /// The watched mailbox.
    pub mailbox: Id16,
    /// Hash of the `HF-Token` the watch was posted with.
    pub hash: Hash32,
    /// The watcher's self wake token.
    pub token: WakeToken,
    /// The sealed notice.
    pub notice: Option<Vec<u8>>,
    /// When it ends (already clamped).
    pub expires: u64,
    /// The keyed hash of the source IP (§8.15 rule 1).
    pub ip: [u8; 16],
    /// The same of its subscriber.
    pub subscriber: [u8; 16],
}

/// What a new pair watch is made of.
pub struct NewPairWatch {
    /// The invite's 22-character nameplate.
    pub nameplate: String,
    /// Hash of the `HF-Token` the watch was posted with.
    pub hash: Hash32,
    /// The inviter's self wake token.
    pub token: WakeToken,
    /// The sealed notice.
    pub notice: Option<Vec<u8>>,
    /// When it ends (already clamped).
    pub expires: u64,
    /// The keyed hash of the source IP (§8.15 rule 1).
    pub ip: [u8; 16],
    /// The same of its subscriber.
    pub subscriber: [u8; 16],
}

/// All the watches.
pub struct Watches {
    cap: usize,
    tables: Mutex<Tables>,
}

impl Watches {
    /// A table of at most `cap` watches.
    #[must_use]
    pub fn new(cap: usize) -> Watches {
        Watches {
            cap,
            tables: Mutex::default(),
        }
    }

    fn tables(&self) -> MutexGuard<'_, Tables> {
        crate::lock(&self.tables)
    }

    /// Adds a watch, or replaces the one with the same token hash and wake token. Returns its id.
    ///
    /// # Errors
    /// `RateLimited` over a limit of §8.7 rule 5; `Internal` without randomness.
    pub fn add(&self, new: NewWatch) -> Result<Id16, Error> {
        let mut t = self.tables();
        let bytes = new.token.encode();
        let same = t.by_key.get(&(new.mailbox, new.hash)).and_then(|ids| {
            ids.iter()
                .find(|i| t.by_id.get(*i).is_some_and(|w| w.token.encode() == bytes))
                .copied()
        });
        if let Some(id) = same {
            t.remove(&id);
            return Ok(insert(&mut t, id, new));
        }
        let held = t.by_key.get(&(new.mailbox, new.hash)).map_or(0, Vec::len);
        if held >= PER_HASH {
            return Err(Error::RateLimited);
        }
        t.fits(&new.ip, &new.subscriber, None)?;
        if t.by_id.len() >= self.cap {
            t.make_room(&new.subscriber)?;
        }
        let id = hf_crypto::random::bytes().map_err(|_| Error::Internal)?;
        Ok(insert(&mut t, id, new))
    }

    /// Adds the pair watch of `nameplate`; the first one wins, but the holder of its token may replace it
    /// (§9.2 rule 6).
    ///
    /// # Errors
    /// `NameplateUsed` while another token's watch is there; `RateLimited` over the limits of §8.7
    /// rule 5; `Internal` without randomness.
    pub fn add_pair(&self, new: NewPairWatch, now: u64) -> Result<Id16, Error> {
        let mut t = self.tables();
        if let Some(id) = t.by_pair.get(&new.nameplate).copied() {
            if t.by_id.get(&id).is_some_and(|w| w.expires > now) {
                if t.by_id.get(&id).is_some_and(|w| w.hash != new.hash) {
                    return Err(Error::NameplateUsed);
                }
                t.fits(&new.ip, &new.subscriber, Some(&id))?;
                t.remove(&id);
                let id = hf_crypto::random::bytes().map_err(|_| Error::Internal)?;
                return Ok(insert_pair(&mut t, id, new));
            }
            t.remove(&id);
        }
        t.fits(&new.ip, &new.subscriber, None)?;
        if t.by_id.len() >= self.cap {
            t.make_room(&new.subscriber)?;
        }
        let id = hf_crypto::random::bytes().map_err(|_| Error::Internal)?;
        Ok(insert_pair(&mut t, id, new))
    }

    /// The pair watch of `nameplate` when due (never tried, or tried 10 minutes ago, and fewer than
    /// three fires); `force` ignores the wait so a participant that connects fires it again, and `skip`
    /// is the token hash of the connection: its holder is the inviter (§8.7 rule 3, §9.2 rule 6).
    pub fn due_pair(
        &self,
        nameplate: &str,
        now: u64,
        force: bool,
        skip: Option<&Hash32>,
    ) -> Option<(Id16, PushRequest)> {
        let mut t = self.tables();
        let id = *t.by_pair.get(nameplate)?;
        let w = t.by_id.get_mut(&id)?;
        if w.expires <= now
            || w.fires >= MAX_PAIR_FIRES
            || skip.is_some_and(|h| *h == w.hash)
            || (!force && w.last_try.is_some_and(|l| l + RETRY > now))
        {
            return None;
        }
        w.last_try = Some(now);
        w.fires += 1;
        let request = PushRequest {
            token: w.token.clone(),
            notice: w.notice.clone(),
            mailbox: None,
            ..PushRequest::default()
        };
        Some((id, request))
    }

    /// The watches of `mailbox` on the token `hashes` that are due (never tried, or last tried 10 minutes
    /// ago), as the requests to send to `hf-push` (§8.7 rule 3), marked as tried at `now`.
    pub fn due(&self, mailbox: &Id16, hashes: &[Hash32], now: u64) -> Vec<(Id16, PushRequest)> {
        let mut t = self.tables();
        let ids: Vec<Id16> = hashes
            .iter()
            .filter_map(|h| t.by_key.get(&(*mailbox, *h)))
            .flatten()
            .copied()
            .collect();
        let mut out = Vec::new();
        for id in ids {
            let Some(w) = t.by_id.get_mut(&id) else {
                continue;
            };
            if w.expires <= now || w.last_try.is_some_and(|l| l + RETRY > now) {
                continue;
            }
            w.last_try = Some(now);
            out.push((
                id,
                PushRequest {
                    token: w.token.clone(),
                    notice: w.notice.clone(),
                    mailbox: None,
                    ..PushRequest::default()
                },
            ));
        }
        out
    }

    /// Marks a watch as not tried: it found no push permit, so it is due again at once.
    pub fn untry(&self, id: &Id16) {
        if let Some(w) = self.tables().by_id.get_mut(id) {
            w.last_try = None;
            if w.nameplate.is_some() {
                w.fires = w.fires.saturating_sub(1);
            }
        }
    }

    /// The `(mailbox, token hash)` pairs that have watches.
    #[must_use]
    pub fn keys(&self) -> Vec<(Id16, Hash32)> {
        self.tables().by_key.keys().copied().collect()
    }

    /// Deletes a watch that `hf-push` settled.
    pub fn finish(&self, id: &Id16) {
        self.tables().remove(id);
    }

    /// Deletes the pair watch of `nameplate`, when a second participant connects (§9.2 rule 6).
    pub fn finish_pair(&self, nameplate: &str) {
        let mut t = self.tables();
        if let Some(id) = t.by_pair.get(nameplate).copied() {
            t.remove(&id);
        }
    }

    /// Forgets the watches that expired.
    pub fn sweep(&self, now: u64) {
        let mut t = self.tables();
        let gone: Vec<Id16> = t
            .by_id
            .iter()
            .filter(|(_, w)| w.expires <= now)
            .map(|(i, _)| *i)
            .collect();
        for id in gone {
            t.remove(&id);
        }
        t.by_id.shrink_to_fit();
        t.by_key.shrink_to_fit();
        t.by_pair.shrink_to_fit();
        t.per_ip.shrink_to_fit();
        t.per_subscriber.shrink_to_fit();
    }

    /// Watches held.
    #[must_use]
    pub fn len(&self) -> usize {
        self.tables().by_id.len()
    }

    /// Whether there are none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

fn insert(t: &mut Tables, id: Id16, new: NewWatch) -> Id16 {
    t.by_key
        .entry((new.mailbox, new.hash))
        .or_default()
        .push(id);
    t.per_ip.entry(new.ip).or_default().push(id);
    t.per_subscriber.entry(new.subscriber).or_default().push(id);
    t.by_id.insert(
        id,
        Watch {
            mailbox: new.mailbox,
            hash: new.hash,
            nameplate: None,
            token: new.token,
            notice: new.notice,
            expires: new.expires,
            ip: new.ip,
            subscriber: new.subscriber,
            last_try: None,
            fires: 0,
        },
    );
    id
}

fn insert_pair(t: &mut Tables, id: Id16, new: NewPairWatch) -> Id16 {
    t.by_pair.insert(new.nameplate.clone(), id);
    t.per_ip.entry(new.ip).or_default().push(id);
    t.per_subscriber.entry(new.subscriber).or_default().push(id);
    t.by_id.insert(
        id,
        Watch {
            mailbox: [0; 16],
            hash: new.hash,
            nameplate: Some(new.nameplate),
            token: new.token,
            notice: new.notice,
            expires: new.expires,
            ip: new.ip,
            subscriber: new.subscriber,
            last_try: None,
            fires: 0,
        },
    );
    id
}
