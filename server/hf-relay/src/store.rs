//! The server mailbox (§8.10) in RAM and, with `data_dir`, on disk. Compiled always, served only when
//! `mailbox.enabled`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use axum::body::Bytes;
use hf_proto::Error;
use hf_proto::common::{Hash32, Id16};
use hf_proto::limits::TOKEN_HASHES_PER_MAILBOX;
use hf_proto::relay::{MailboxItem, TokenUpdate};

use crate::config::Mailbox as Config;

mod disk;

use disk::{encode, load, path};

/// Objects held for one mailbox.
const OBJECTS_PER_MAILBOX: usize = 4096;
struct Object(Bytes, u64, Hash32);
#[derive(Default)]
struct Held {
    tokens: HashSet<Hash32>,
    objects: BTreeMap<(Id16, u64), Object>,
    transfers: HashMap<Id16, u64>,
    bytes: u64,
}
#[derive(Default)]
struct Tables {
    held: HashMap<Id16, Held>,
    bytes: u64,
    tokens: usize,
}
/// All that the server mailbox holds.
pub struct Store {
    config: Config,
    dir: Option<PathBuf>,
    token_budget: usize,
    tables: Mutex<Tables>,
}
impl Store {
    /// An empty store with the limits of `config`, holding at most `token_budget` token hashes for all
    /// mailboxes together. Objects kept in `config.data_dir` are loaded.
    #[must_use]
    pub fn new(config: &Config, token_budget: usize) -> Store {
        let dir = config.data_dir.clone();
        let tables = Mutex::new(dir.as_deref().map(load).unwrap_or_default());
        Store {
            config: config.clone(),
            dir,
            token_budget,
            tables,
        }
    }
    fn tables(&self) -> MutexGuard<'_, Tables> {
        crate::lock(&self.tables)
    }
    /// Whether `hash` was registered for `mailbox` while it was offline.
    #[must_use]
    pub fn token_known(&self, mailbox: &Id16, hash: &Hash32) -> bool {
        self.tables()
            .held
            .get(mailbox)
            .is_some_and(|h| h.tokens.contains(hash))
    }
    /// Applies a `token-update`; one that is refused changes nothing.
    ///
    /// # Errors
    /// `BadRequest` over 4096 hashes, `RateLimited` when the store's budget of hashes is spent.
    pub fn update_tokens(&self, mailbox: Id16, update: &TokenUpdate) -> Result<(), Error> {
        let mut t = self.tables();
        let mut next = t
            .held
            .get(&mailbox)
            .map(|h| h.tokens.clone())
            .unwrap_or_default();
        let before = next.len();
        for h in &update.remove {
            next.remove(h);
        }
        next.extend(update.add.iter().copied());
        if next.len() as u64 > TOKEN_HASHES_PER_MAILBOX {
            return Err(Error::BadRequest);
        }
        if t.tokens - before + next.len() > self.token_budget {
            return Err(Error::RateLimited);
        }
        t.tokens = t.tokens - before + next.len();
        t.held.entry(mailbox).or_default().tokens = next;
        Ok(())
    }
    /// Whether `size` bytes for object `key` of `mailbox`, stored with `token`, fit, judged before the
    /// body is read.
    ///
    /// # Errors
    /// See [`Store::put`].
    pub fn room(
        &self,
        mailbox: &Id16,
        key: &(Id16, u64),
        token: &Hash32,
        size: u64,
    ) -> Result<(), Error> {
        self.fits(&self.tables(), mailbox, key, Some(token), size)
    }
    fn fits(
        &self,
        t: &Tables,
        mailbox: &Id16,
        key: &(Id16, u64),
        token: Option<&Hash32>,
        size: u64,
    ) -> Result<(), Error> {
        let held = t.held.get(mailbox);
        let existing = held.and_then(|h| h.objects.get(key));
        if existing.is_some_and(|o| token.is_some_and(|tok| *tok != o.2)) {
            return Ok(());
        }
        let before = existing.map_or(0, |o| o.0.len() as u64);
        let transfer = held
            .and_then(|h| h.transfers.get(&key.0))
            .copied()
            .unwrap_or(0);
        if transfer - before + size > self.config.transfer_max {
            return Err(Error::QuotaExceeded);
        }
        let (mine, count) = held.map_or((0, 0), |h| (h.bytes, h.objects.len()));
        let over = mine - before + size > self.config.per_mailbox_bytes
            || t.bytes - before + size > self.config.total_bytes
            || (existing.is_none() && count >= OBJECTS_PER_MAILBOX);
        if over {
            return Err(Error::QuotaExceeded);
        }
        Ok(())
    }

    /// The mailboxes that hold objects: the mailbox table must not evict them.
    #[must_use]
    pub fn holders(&self) -> HashSet<Id16> {
        self.tables()
            .held
            .iter()
            .filter(|(_, h)| !h.objects.is_empty())
            .map(|(id, _)| *id)
            .collect()
    }

    /// Stores object `n` of `transfer` as received; a repeated `PUT` keeps the first deadline. Only
    /// the token that stored it replaces it; another token leaves it as it is.
    ///
    /// # Errors
    /// `QuotaExceeded` over `transfer_max` or the bytes of the mailbox or of all, `Internal` when
    /// `data_dir` cannot be written.
    pub fn put(&self, mailbox: Id16, key: (Id16, u64), data: Bytes, now: u64) -> Result<(), Error> {
        self.put_with(mailbox, key, data, None, now)
    }

    /// Stores object `n` of `transfer` for `token`, as [`Store::put`] does.
    ///
    /// # Errors
    /// See [`Store::put`].
    pub fn put_by(
        &self,
        mailbox: Id16,
        key: (Id16, u64),
        token: Hash32,
        data: Bytes,
        now: u64,
    ) -> Result<(), Error> {
        self.put_with(mailbox, key, data, Some(token), now)
    }

    fn put_with(
        &self,
        mailbox: Id16,
        key: (Id16, u64),
        data: Bytes,
        token: Option<Hash32>,
        now: u64,
    ) -> Result<(), Error> {
        let size = data.len() as u64;
        let mut t = self.tables();
        let existing = t
            .held
            .get(&mailbox)
            .and_then(|h| h.objects.get(&key))
            .map(|o| (o.1, o.2));
        if existing.is_some_and(|(_, stored)| token.is_some_and(|tok| tok != stored)) {
            return Ok(());
        }
        self.fits(&t, &mailbox, &key, token.as_ref(), size)?;
        let until = existing.map_or(now + self.config.hold_ttl_secs, |(until, _)| until);
        let stored = token.unwrap_or_else(|| existing.map_or([0; 32], |(_, stored)| stored));
        let object = Object(data, until, stored);
        self.save(&mailbox, &key, &object)?;
        add(&mut t, mailbox, key, object);
        Ok(())
    }

    fn save(&self, mailbox: &Id16, key: &(Id16, u64), object: &Object) -> Result<(), Error> {
        let Some(dir) = &self.dir else { return Ok(()) };
        std::fs::create_dir_all(dir).map_err(|_| Error::Internal)?;
        let target = path(dir, mailbox, key);
        let temp = target.with_extension("tmp");
        std::fs::write(&temp, encode(mailbox, key, object)).map_err(|_| Error::Internal)?;
        std::fs::rename(&temp, &target).map_err(|_| Error::Internal)
    }

    /// The transfers held for `mailbox`.
    #[must_use]
    pub fn list(&self, mailbox: &Id16) -> Vec<MailboxItem> {
        let t = self.tables();
        let Some(held) = t.held.get(mailbox) else {
            return Vec::new();
        };
        let mut items: BTreeMap<Id16, MailboxItem> = BTreeMap::new();
        for ((transfer, _), o) in &held.objects {
            let item = items.entry(*transfer).or_insert_with(|| MailboxItem {
                transfer: *transfer,
                deleted_at: o.1,
                ..MailboxItem::default()
            });
            item.objects += 1;
            item.bytes += o.0.len() as u64;
            item.deleted_at = item.deleted_at.min(o.1);
        }
        items.into_values().collect()
    }

    /// One object; the copy shares its bytes, so the lock is held only for the lookup.
    #[must_use]
    pub fn get(&self, mailbox: &Id16, key: &(Id16, u64)) -> Option<Bytes> {
        let t = self.tables();
        t.held.get(mailbox)?.objects.get(key).map(|o| o.0.clone())
    }

    /// Deletes every object of `transfer`, from memory and from `data_dir`.
    ///
    /// # Errors
    /// `Internal` when `data_dir` cannot remove a file.
    pub fn delete(&self, mailbox: &Id16, transfer: &Id16) -> Result<(), Error> {
        let mut t = self.tables();
        let mut gone = Vec::new();
        let mut freed = 0;
        let mut empty = false;
        if let Some(held) = t.held.get_mut(mailbox) {
            let keys: Vec<_> = held
                .objects
                .keys()
                .filter(|(tr, _)| tr == transfer)
                .copied()
                .collect();
            for key in keys {
                if let Some(o) = take(held, &key) {
                    freed += o.0.len() as u64;
                    if let Some(dir) = &self.dir {
                        gone.push(path(dir, mailbox, &key));
                    }
                }
            }
            empty = held.tokens.is_empty() && held.objects.is_empty();
        }
        t.bytes -= freed;
        if empty {
            t.held.remove(mailbox);
        }
        drop(t);
        for p in &gone {
            match std::fs::remove_file(p) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return Err(Error::Internal),
            }
        }
        Ok(())
    }

    /// Bytes held for all mailboxes.
    #[must_use]
    pub fn bytes(&self) -> u64 {
        self.tables().bytes
    }

    /// Deletes objects past `HOLD_TTL`, and the token hashes of mailboxes not in `registered`.
    /// Objects stay across a restart even when their mailbox is not registered yet.
    pub fn sweep(&self, now: u64, registered: &[Id16]) {
        let keep: HashSet<&Id16> = registered.iter().collect();
        let mut gone = Vec::new();
        let mut t = self.tables();
        for (id, held) in &mut t.held {
            if !keep.contains(id) {
                held.tokens.clear();
            }
            held.objects.retain(|key, o| {
                if o.1 > now {
                    return true;
                }
                if let Some(dir) = &self.dir {
                    gone.push(path(dir, id, key));
                }
                false
            });
            held.bytes = 0;
            held.transfers.clear();
            for (key, o) in &held.objects {
                let size = o.0.len() as u64;
                held.bytes += size;
                *held.transfers.entry(key.0).or_default() += size;
            }
        }
        t.held
            .retain(|_, h| !h.tokens.is_empty() || !h.objects.is_empty());
        t.tokens = t.held.values().map(|h| h.tokens.len()).sum();
        t.bytes = t.held.values().map(|h| h.bytes).sum();
        drop(t);
        for p in gone {
            _ = std::fs::remove_file(p);
        }
    }
}

fn add(t: &mut Tables, mailbox: Id16, key: (Id16, u64), o: Object) {
    let size = o.0.len() as u64;
    let held = t.held.entry(mailbox).or_default();
    if let Some(old) = held.objects.insert(key, o) {
        let old = old.0.len() as u64;
        held.bytes -= old;
        t.bytes -= old;
        if let Some(bytes) = held.transfers.get_mut(&key.0) {
            *bytes -= old;
        }
    }
    held.bytes += size;
    t.bytes += size;
    *held.transfers.entry(key.0).or_default() += size;
}

fn take(held: &mut Held, key: &(Id16, u64)) -> Option<Object> {
    let o = held.objects.remove(key)?;
    let size = o.0.len() as u64;
    held.bytes -= size;
    if let Some(bytes) = held.transfers.get_mut(&key.0) {
        *bytes -= size;
        if *bytes == 0 {
            held.transfers.remove(&key.0);
        }
    }
    Some(o)
}
