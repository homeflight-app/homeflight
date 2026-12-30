//! The direct way in: each device's objects in their order, and the devices beside each other, so that a
//! slow one holds back no other.

use std::collections::{HashMap, VecDeque};
use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;

use futures_util::FutureExt;
use futures_util::future::BoxFuture;
use futures_util::stream::{FuturesUnordered, StreamExt};
use hf_transport_iroh::{IncomingObject, IrohTransport, PathKind};
use iroh::EndpointId;
use tokio::sync::mpsc;
use tokio::time::timeout;

use super::{Incoming, Pool, Step, fit, forward};
use crate::error::Error;
use crate::service::links::Kept;
use crate::service::moved::Moved;

/// A read that takes longer is slow.
const LONG: Duration = Duration::from_secs(5);

/// The most objects of one device that wait for the one before: more than its connection opens at once.
const WAITING: usize = 16;

pub(super) async fn direct_task(
    direct: Arc<IrohTransport>,
    pool: Arc<Pool>,
    tx: mpsc::Sender<Result<Incoming, Error>>,
    moved: Arc<Moved>,
) -> Option<Kept> {
    let turn = |object: IncomingObject| {
        let (pool, tx, moved) = (&pool, &tx, &moved);
        async move {
            let peer = object.peer;
            let step = read_direct(object, pool, moved).await;
            (peer, forward(tx, step).await)
        }
        .boxed()
    };
    // Each device being read, with what came from it since.
    let mut waiting: HashMap<EndpointId, VecDeque<IncomingObject>> = HashMap::new();
    let mut reading: FuturesUnordered<BoxFuture<'_, (EndpointId, bool)>> = FuturesUnordered::new();
    loop {
        tokio::select! {
            biased;
            () = tx.closed() => break,
            Some((peer, open)) = reading.next() => {
                if !open {
                    break;
                }
                if let Some(object) = waiting.get_mut(&peer).and_then(VecDeque::pop_front) {
                    reading.push(turn(object));
                } else {
                    waiting.remove(&peer);
                }
            }
            object = direct.accept() => {
                let Some(object) = object else {
                    let closed = Error::Iroh("the endpoint closed".into());
                    forward(&tx, Step::Fatal(closed)).await;
                    break;
                };
                if let Some(queue) = waiting.get_mut(&object.peer) {
                    if queue.len() < WAITING {
                        queue.push_back(object);
                    }
                } else {
                    waiting.insert(object.peer, VecDeque::new());
                    reading.push(turn(object));
                }
            }
        }
    }
    // Those handed over just now are at their end.
    while let Some(Some((peer, _))) = reading.next().now_or_never() {
        if waiting.get(&peer).is_some_and(VecDeque::is_empty) {
            waiting.remove(&peer);
        }
    }
    // The sender of one cut while it was read, or not read yet, must see it fail.
    let kept = tx.is_closed() && pool.whole() && waiting.is_empty();
    drop(reading);
    if kept {
        return Some(Kept(Some(direct)));
    }
    direct.close().await;
    None
}

/// `object` read whole: its header fields and its bytes.
pub(super) async fn read_direct(object: IncomingObject, pool: &Arc<Pool>, moved: &Moved) -> Step {
    let (transfer, n) = (object.header.transfer_id, object.header.n);
    // A chunk of a transfer not accepted is not read (§4.6 step 8).
    if n > 0 && moved.is_held(&transfer) {
        return Step::Skip;
    }
    let Some(mut bytes) = pool.take().await else {
        return Step::Skip;
    };
    if fit(&mut bytes, n, object.header.length).is_err() {
        pool.give(bytes);
        return Step::Skip;
    }
    let length = object.header.length;
    // It gives up by itself when no byte comes.
    let read = {
        let mut read = pin!(object.copy_telling(&mut bytes));
        if let Ok(read) = timeout(LONG, &mut read).await {
            read
        } else {
            let lent = pool.lend();
            let read = read.await;
            if lent {
                pool.back().await;
            }
            read
        }
    };
    if let Ok((_, path)) = read {
        moved.received(length, matches!(path, PathKind::Relay));
        Step::Send(Incoming {
            transfer,
            n,
            bytes,
            pipe: false,
            pool: Some(Arc::clone(pool)),
            seen: None,
        })
    } else {
        // Its sender saw it fail and sends it again, so asking would have it sent twice.
        pool.give(bytes);
        Step::Skip
    }
}
