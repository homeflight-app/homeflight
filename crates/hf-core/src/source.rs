//! Where the next object comes from: one task per way in reads whole objects and hands them over,
//! so cancelling `Source::next` loses nothing.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Duration;

use hf_proto::common::Id16;
use hf_proto::envelope::chunk::object_max;
use hf_proto::relay::PipeOffer;
use hf_transport_relay::ClientError;
use tokio::sync::{Mutex, mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::{Instant, timeout_at};

use crate::error::Error;
use crate::pipe;
use crate::service::links::{Endpoint, Kept};
use crate::service::moved::Moved;

#[cfg(feature = "iroh")]
mod direct;
#[cfg(feature = "iroh")]
use direct::direct_task;

/// The most objects whose bytes are in memory at once on this side: one pooled buffer per object in
/// flight, and [`SLOW`] more.
const OBJECTS: usize = 2;

/// The most slow reads whose buffers are not counted, so that they hold back no other device.
#[cfg(feature = "iroh")]
const SLOW: usize = 3;

/// How long nothing comes before a round that ends looks whether something is still on its way.
const QUIET: Duration = Duration::from_millis(50);

/// The buffers the two ways in read objects into: one is taken before a read and given back when the
/// object is dropped, so no read allocates a buffer of its own.
pub(crate) struct Pool {
    free: mpsc::Sender<Vec<u8>>,
    spare: Mutex<mpsc::Receiver<Vec<u8>>>,
    /// The buffers lent beside the counted ones.
    lent: AtomicUsize,
}

impl Pool {
    fn new() -> Arc<Self> {
        let (free, spare) = mpsc::channel(OBJECTS);
        for _ in 0..OBJECTS {
            _ = free.try_send(Vec::new());
        }
        Arc::new(Self {
            free,
            spare: Mutex::new(spare),
            lent: AtomicUsize::new(0),
        })
    }

    /// A free buffer, cleared; waits while all [`OBJECTS`] buffers are in flight.
    async fn take(&self) -> Option<Vec<u8>> {
        self.spare.lock().await.recv().await
    }

    /// Gives a buffer back, cleared and keeping its capacity.
    fn give(&self, mut bytes: Vec<u8>) {
        bytes.clear();
        _ = self.free.try_send(bytes);
    }

    /// Counts the buffer of a slow read no more: another takes its place. `false` when [`SLOW`] are so.
    #[cfg(feature = "iroh")]
    fn lend(&self) -> bool {
        let more = |lent| (lent < SLOW).then_some(lent + 1);
        let lent = self.lent.fetch_update(Relaxed, Relaxed, more).is_ok();
        if lent {
            self.give(Vec::new());
        }
        lent
    }

    /// Counts a lent buffer again, in the place of a free one.
    #[cfg(feature = "iroh")]
    async fn back(&self) {
        drop(self.take().await);
        self.lent.fetch_sub(1, Relaxed);
    }

    /// Whether every buffer is back: no object is being read nor waits to be handled.
    fn whole(&self) -> bool {
        if self.lent.load(Relaxed) > 0 {
            return false;
        }
        let spare = self.spare.try_lock();
        spare.is_ok_and(|spare| spare.len() == OBJECTS)
    }
}

/// An object off either source: its transfer id, index and bytes.
pub struct Incoming {
    /// The transfer the object belongs to.
    pub transfer: Id16,
    /// The object's index in the transfer.
    pub n: u64,
    /// The object's bytes.
    pub bytes: Vec<u8>,
    /// Whether it came by the relay pipe, not by iroh.
    pub pipe: bool,
    /// The pool this object's buffer goes back to; `None` for one read from a file.
    pub(crate) pool: Option<Arc<Pool>>,
    /// Dropped with a head once it was handled, so that nothing after it is read before.
    pub(crate) seen: Option<oneshot::Sender<()>>,
}

impl Drop for Incoming {
    fn drop(&mut self) {
        if let Some(pool) = &self.pool {
            pool.give(std::mem::take(&mut self.bytes));
        }
    }
}

/// Where the next object comes from: iroh, or the relay pipe when this home has a relay (§8.6).
pub struct Source {
    objects: mpsc::Receiver<Result<Incoming, Error>>,
    /// Marked when the round ends: no new offer of the relay pipe is taken.
    ending: watch::Sender<bool>,
    pool: Arc<Pool>,
    tasks: Vec<JoinHandle<Option<Kept>>>,
}

impl Source {
    /// Starts one task per way in: each reads whole objects and sends them through a bounded channel.
    pub(crate) fn new(
        direct: Option<Endpoint>,
        pipe: Option<pipe::Receiver>,
        moved: Arc<Moved>,
    ) -> Self {
        let (tx, objects) = mpsc::channel(1);
        let (ending, ended) = watch::channel(false);
        let pool = Pool::new();
        let mut tasks = Vec::new();
        if let Some(direct) = direct {
            let (pool, tx) = (Arc::clone(&pool), tx.clone());
            tasks.push(tokio::spawn(direct_task(
                direct,
                pool,
                tx,
                Arc::clone(&moved),
            )));
        }
        if let Some(pipe) = pipe {
            let pool = Arc::clone(&pool);
            tasks.push(tokio::spawn(pipe_task(pipe, pool, tx, ended, moved)));
        }
        Self {
            objects,
            ending,
            pool,
            tasks,
        }
    }

    /// The next object a paired device pushes: its header fields and its bytes.
    ///
    /// # Errors
    /// `Iroh` or `Relay` when a way in closes: the endpoint or the live connection.
    pub async fn next(&mut self) -> Result<Incoming, Error> {
        match self.objects.recv().await {
            Some(object) => object,
            None => Err(Error::Iroh("receiving ended".into())),
        }
    }

    /// The next object of a round that ends: its sender was told that it arrived, or is about to be.
    /// The relay pipe takes no new one; the direct path confirms what comes by itself, so it is read to
    /// the end. `None` at `until`, or in a quiet moment for which `over` says yes, told whether nothing
    /// is being read.
    pub(crate) async fn rest(
        &mut self,
        until: Instant,
        over: impl Fn(bool) -> bool,
    ) -> Option<Incoming> {
        self.ending.send_replace(true);
        loop {
            let quiet = Instant::now() + QUIET;
            match timeout_at(quiet, self.objects.recv()).await {
                Ok(Some(Ok(object))) => return Some(object),
                Ok(None) => return None,
                // Also past `until`, what is already here has this moment to be handed over.
                Err(_) if Instant::now() >= until || over(self.pool.whole()) => return None,
                // One way in closed, and the other may still have something; or it is not over.
                Ok(Some(Err(_))) | Err(_) => {}
            }
        }
    }

    /// Ends the tasks and both ways in, whatever they are doing.
    pub async fn close(self) {
        if let Some(kept) = self.end().await {
            kept.close().await;
        }
    }

    /// Ends the tasks and the relay's way in; the endpoint is given back open when no object was cut.
    pub(crate) async fn end(self) -> Option<Kept> {
        let Source { objects, tasks, .. } = self;
        // Every task ends when it sees the receiver gone.
        drop(objects);
        let mut kept = None;
        for task in tasks {
            kept = kept.or(task.await.ok().flatten());
        }
        kept
    }
}

/// Makes room in `bytes` for an object of `length` bytes, bounded by the object's maximum: clears it,
/// grows it only when its capacity is smaller, and never shrinks it.
pub(crate) fn fit(bytes: &mut Vec<u8>, n: u64, length: u64) -> Result<(), Error> {
    if length == 0 || length > object_max(n) {
        return Err(Error::Relay(ClientError::Protocol));
    }
    let want = usize::try_from(length).unwrap_or(0);
    bytes.clear();
    if bytes.capacity() < want {
        bytes.reserve_exact(want);
        #[cfg(test)]
        ALLOCS.set(ALLOCS.get() + 1);
    }
    Ok(())
}

#[cfg(test)]
thread_local! {
    /// Per thread: the tests that run beside this one make buffers too.
    static ALLOCS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// What reading one object produced.
enum Step {
    Send(Incoming),
    /// The object was dropped: its read failed or its bytes stopped.
    Skip,
    /// The way in closed and no more objects will come.
    Fatal(Error),
}

#[cfg(not(feature = "iroh"))]
#[allow(clippy::unused_async)]
async fn direct_task(
    _direct: Endpoint,
    _pool: Arc<Pool>,
    _tx: mpsc::Sender<Result<Incoming, Error>>,
    _moved: Arc<Moved>,
) -> Option<Kept> {
    // Nothing ever comes this way.
    None
}

async fn pipe_task(
    mut pipe: pipe::Receiver,
    pool: Arc<Pool>,
    tx: mpsc::Sender<Result<Incoming, Error>>,
    mut ending: watch::Receiver<bool>,
    moved: Arc<Moved>,
) -> Option<Kept> {
    loop {
        let open = !*ending.borrow();
        let offer = tokio::select! {
            biased;
            () = tx.closed() => break,
            Ok(()) = ending.changed() => continue,
            offer = pipe.offer_unless(|t| moved.is_held(t)), if open => offer,
        };
        // The relay may tell the sender yes before the last bytes are here: a read that began goes on.
        let step = tokio::select! {
            biased;
            () = tx.closed() => break,
            step = read_pipe(&mut pipe, offer, &pool, &moved) => step,
        };
        if !forward(&tx, step).await {
            break;
        }
    }
    pipe.close().await;
    None
}

/// Hands a step to `Source::next`; `false` when the receiver is gone or the step was fatal.
async fn forward(tx: &mpsc::Sender<Result<Incoming, Error>>, step: Step) -> bool {
    match step {
        Step::Skip => true,
        Step::Send(mut object) => {
            let (seen, handled) = oneshot::channel();
            let head = object.n == 0;
            object.seen = head.then_some(seen);
            let sent = tx.send(Ok(object)).await.is_ok();
            if sent && head {
                // An error too: the head was dropped.
                let _ = handled.await;
            }
            sent
        }
        Step::Fatal(e) => {
            let _ = tx.send(Err(e)).await;
            false
        }
    }
}

/// An object that did not come whole, handed on without bytes, which no object lacks, for the sender to
/// be asked. A head has nothing to be asked for.
fn lost(transfer: Id16, n: u64, mut bytes: Vec<u8>, pool: &Arc<Pool>) -> Step {
    if n == 0 {
        pool.give(bytes);
        return Step::Skip;
    }
    bytes.clear();
    let (pool, seen) = (Some(Arc::clone(pool)), None);
    Step::Send(Incoming {
        transfer,
        n,
        bytes,
        pipe: true,
        pool,
        seen,
    })
}

/// The object of `offer` on the relay pipe, read whole: its transfer id, index and bytes.
async fn read_pipe(
    pipe: &mut pipe::Receiver,
    offer: Result<PipeOffer, Error>,
    pool: &Arc<Pool>,
    moved: &Moved,
) -> Step {
    let offer = match offer {
        Ok(offer) => offer,
        Err(e) => return Step::Fatal(e),
    };
    let Some(mut bytes) = pool.take().await else {
        return Step::Skip;
    };
    match pipe.fetch(offer, &mut bytes).await {
        Ok((transfer, n)) => {
            moved.received(bytes.len() as u64, true);
            Step::Send(Incoming {
                transfer,
                n,
                bytes,
                pipe: true,
                pool: Some(Arc::clone(pool)),
                seen: None,
            })
        }
        Err(_) => {
            if let Some((transfer, n)) = pipe.take_failed() {
                lost(transfer, n, bytes, pool)
            } else {
                pool.give(bytes);
                Step::Skip
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
