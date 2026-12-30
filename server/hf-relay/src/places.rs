//! The places for simultaneous connections, bounded so that all fit in memory. A connection holds its place for
//! good once its device proved itself; until then, with none left, the oldest loses it to a new one, or a few
//! addresses that say nothing would keep everyone out.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

use hf_proto::Error;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, oneshot};

/// Why a connection has proved nothing, in the order in which they lose their places.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Unproven {
    /// A live connection before its `hello` is accepted.
    NoHello,
    /// A pairing channel, which never proves anything to the relay.
    Pairing,
}

type Key = (Unproven, u64);

/// The permit of an unproven connection, and what tells it that it lost it by being dropped.
type Unsure = (OwnedSemaphorePermit, oneshot::Sender<()>);

#[derive(Default)]
struct Table {
    next: u64,
    unsure: BTreeMap<Key, Unsure>,
}

/// All the places.
pub struct Places {
    free: Arc<Semaphore>,
    table: Mutex<Table>,
}

/// A place; free again on drop.
pub struct Place {
    places: Arc<Places>,
    key: Key,
    lost: oneshot::Receiver<()>,
    kept: Option<OwnedSemaphorePermit>,
}

impl Places {
    /// `count` places.
    #[must_use]
    pub fn new(count: usize) -> Arc<Places> {
        Arc::new(Places {
            free: Arc::new(Semaphore::new(count)),
            table: Mutex::default(),
        })
    }

    fn table(&self) -> MutexGuard<'_, Table> {
        crate::lock(&self.table)
    }

    /// A free place, or that of the oldest unproven connection.
    ///
    /// # Errors
    /// `RateLimited` when proven connections hold them all.
    pub fn take(self: &Arc<Self>, why: Unproven) -> Result<Place, Error> {
        let mut t = self.table();
        let permit = match self.free.clone().try_acquire_owned() {
            Ok(permit) => permit,
            Err(_) => t.unsure.pop_first().ok_or(Error::RateLimited)?.1.0,
        };
        t.next += 1;
        let (key, (tell, lost)) = ((why, t.next), oneshot::channel());
        t.unsure.insert(key, (permit, tell));
        Ok(Place {
            places: self.clone(),
            key,
            lost,
            kept: None,
        })
    }

    /// How many are free.
    #[must_use]
    pub fn available_permits(&self) -> usize {
        self.free.available_permits()
    }
}

impl Place {
    /// Ends when another connection takes this place, before [`Place::keep`].
    pub async fn lost(&mut self) {
        _ = (&mut self.lost).await;
    }

    /// The device proved itself: from now on nobody takes its place.
    ///
    /// # Errors
    /// `RateLimited` when another connection has just taken it.
    pub fn keep(&mut self) -> Result<(), Error> {
        let held = self.places.table().unsure.remove(&self.key);
        self.kept = Some(held.ok_or(Error::RateLimited)?.0);
        Ok(())
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.places.table().unsure.remove(&self.key);
    }
}
