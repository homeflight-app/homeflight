//! A keyed rate limiter (GCRA, the algorithm `governor` uses) with a capped table per level. A key already in a
//! table keeps its own allowance; a new key takes the first of its wider keys whose table has room, so a full
//! table makes a flood share buckets with its own neighbours only.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use hf_proto::Error;

/// A full table is scanned for recovered keys at most this often, so a flood does not scan it on every request.
const PRUNE_NANOS: u64 = 1_000_000_000;

struct Level<K> {
    /// Theoretical arrival time of each key, nanoseconds since `start`.
    tat: HashMap<K, u64>,
    pruned: u64,
}

/// One limiter: `burst` hits at once, then one per `interval`.
pub struct Keyed<K> {
    interval: u64,
    tolerance: u64,
    cap: usize,
    start: Instant,
    levels: Mutex<Vec<Level<K>>>,
}

fn nanos(d: Duration) -> u64 {
    u64::try_from(d.as_nanos()).unwrap_or(u64::MAX)
}

impl<K: Hash + Eq + Clone> Keyed<K> {
    /// `n` hits per `period` with a burst of `burst`, `levels` tables of at most `cap` keys each.
    pub fn new(period: Duration, n: u32, burst: u32, cap: usize, levels: usize) -> Keyed<K> {
        let interval = nanos(period) / u64::from(n.max(1));
        Keyed {
            interval,
            tolerance: interval.saturating_mul(u64::from(burst.max(1) - 1)),
            cap,
            start: Instant::now(),
            levels: Mutex::new(
                (0..levels)
                    .map(|_| Level {
                        tat: HashMap::new(),
                        pruned: 0,
                    })
                    .collect(),
            ),
        }
    }

    fn levels(&self) -> MutexGuard<'_, Vec<Level<K>>> {
        crate::lock(&self.levels)
    }

    /// Counts a hit for the first of `keys` (narrowest first, one per level) that is already held or fits. The
    /// last level takes any key: its keys must come from a small fixed set.
    ///
    /// # Errors
    /// `RateLimited` over the rate, or when no level has room.
    pub fn check(&self, keys: &[K]) -> Result<(), Error> {
        let now = nanos(self.start.elapsed());
        let mut levels = self.levels();
        let last = levels.len().saturating_sub(1);
        for (i, (level, key)) in levels.iter_mut().zip(keys).enumerate() {
            let held = level.tat.contains_key(key) || i == last;
            if !held && level.tat.len() >= self.cap && now >= level.pruned + PRUNE_NANOS {
                level.tat.retain(|_, tat| *tat > now);
                level.pruned = now;
            }
            if held || level.tat.len() < self.cap {
                let tat = level.tat.get(key).copied().unwrap_or(now).max(now);
                if tat - now > self.tolerance {
                    return Err(Error::RateLimited);
                }
                level.tat.insert(key.clone(), tat + self.interval);
                return Ok(());
            }
        }
        Err(Error::RateLimited)
    }

    /// Forgets the keys whose allowance has fully recovered.
    pub fn sweep(&self) {
        let now = nanos(self.start.elapsed());
        for level in self.levels().iter_mut() {
            level.tat.retain(|_, tat| *tat > now);
            level.tat.shrink_to_fit();
        }
    }

    /// Keys held in all levels.
    pub fn len(&self) -> usize {
        self.levels().iter().map(|l| l.tat.len()).sum()
    }
}
