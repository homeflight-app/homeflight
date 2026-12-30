//! The two ways an object leaves: iroh and the relay pipe, each also hearing the receiver's answers.

use std::io::{self, Cursor};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use hf_proto::common::Id16;
#[cfg(feature = "iroh")]
use hf_proto::envelope::chunk::ObjectHeader;
#[cfg(feature = "iroh")]
use hf_transport_iroh::PathKind;
use tokio::io::{AsyncRead, ReadBuf};
use tokio::sync::{Mutex, broadcast, watch};
use tokio::time::Instant;

use crate::error::Error;
#[cfg(feature = "iroh")]
use crate::net;
use crate::peer;
use crate::pipe;
#[cfg(feature = "iroh")]
use crate::route::route;
use crate::route::{RELAY_ROUTE, Route};
use crate::service::links::Wire;
use crate::state::State;

/// How long the first object of a try may wait for a connection to leave on.
pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// The longest an object may stay where nothing moves on the direct path, for the most patient send. Well
/// under the time in which the queue stops a whole push, so that the pipe gets its turn.
#[cfg(feature = "iroh")]
const STILL: Duration = Duration::from_mins(1);

/// What `moved` says of a relay object all read, while its `PUT` waits for the answer.
pub(crate) const ALL_LEFT: u64 = u64::MAX;

/// An object on its way, which tells how many of its bytes have been taken.
struct Leaving {
    bytes: Cursor<Vec<u8>>,
    moved: watch::Sender<u64>,
    /// Says [`ALL_LEFT`] instead of the last count.
    marks_end: bool,
}

impl Leaving {
    fn new(bytes: Vec<u8>, moved: &watch::Sender<u64>) -> Self {
        Leaving {
            bytes: Cursor::new(bytes),
            moved: moved.clone(),
            marks_end: false,
        }
    }
}

impl AsyncRead for Leaving {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let read = Pin::new(&mut self.bytes).poll_read(cx, buf);
        let taken = self.bytes.position();
        let all = self.marks_end && taken == self.bytes.get_ref().len() as u64;
        self.moved.send_replace(if all { ALL_LEFT } else { taken });
        read
    }
}

/// What `attempt` ends with, unless nothing of it has `moved` within [`CONNECT_TIMEOUT`].
#[cfg(feature = "iroh")]
async fn connected<T>(
    attempt: impl Future<Output = Result<T, Error>>,
    mut moved: watch::Receiver<u64>,
) -> Result<T, Error> {
    tokio::pin!(attempt);
    tokio::select! {
        biased;
        done = &mut attempt => return done,
        _ = moved.changed() => {}
        () = tokio::time::sleep(CONNECT_TIMEOUT) => {
            return Err(Error::Iroh("iroh did not connect in 10 s".into()));
        }
    }
    attempt.await
}

/// The answers the receiving side heard, shared by the two ways of one send.
#[derive(Clone)]
pub(crate) struct Replies(Arc<Mutex<broadcast::Receiver<Vec<u8>>>>);

impl Replies {
    pub(crate) fn new(heard: broadcast::Receiver<Vec<u8>>) -> Self {
        Replies(Arc::new(Mutex::new(heard)))
    }

    /// The next one within `limit`.
    async fn next(&self, limit: Duration) -> Option<Vec<u8>> {
        let deadline = Instant::now() + limit;
        let mut heard = self.0.lock().await;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match tokio::time::timeout(left, heard.recv()).await {
                Ok(Ok(bytes)) => return Some(bytes),
                Ok(Err(broadcast::error::RecvError::Lagged(_))) => {}
                _ => return None,
            }
        }
    }
}

pub(crate) trait Link {
    async fn send(&mut self, n: u64, bytes: Vec<u8>) -> Result<Route, Error>;
    async fn restart(&mut self);
    /// The next object 0 that arrives on this link within `limit`.
    async fn reply(&mut self, _limit: Duration) -> Option<Vec<u8>> {
        None
    }
}
pub(crate) struct NoLink;
impl Link for NoLink {
    async fn send(&mut self, _n: u64, _bytes: Vec<u8>) -> Result<Route, Error> {
        Err(Error::Iroh("no path".into()))
    }
    async fn restart(&mut self) {}
}

/// The direct way of a send to `peer` that insists for `retry_for`.
#[cfg(feature = "iroh")]
#[allow(clippy::unnecessary_wraps)] // `None` without iroh.
pub(crate) fn direct<'a>(
    state: &'a State,
    peer: &'a peer::Peer,
    transfer: Id16,
    wire: Wire,
    replies: Replies,
    moved: watch::Sender<u64>,
    retry_for: Duration,
) -> Option<IrohDirect<'a>> {
    // One round is no sign of haste.
    let still = if retry_for.is_zero() {
        STILL
    } else {
        retry_for.clamp(CONNECT_TIMEOUT, STILL)
    };
    Some(IrohDirect {
        still,
        state,
        peer,
        transfer,
        wire,
        replies,
        moved,
        first: true,
    })
}

/// A build without iroh has no direct way.
#[cfg(not(feature = "iroh"))]
pub(crate) fn direct(
    _state: &State,
    _peer: &peer::Peer,
    _transfer: Id16,
    _wire: Wire,
    _replies: Replies,
    _moved: watch::Sender<u64>,
    _retry_for: Duration,
) -> Option<NoLink> {
    None
}

#[cfg(feature = "iroh")]
pub(crate) struct IrohDirect<'a> {
    /// How long nothing may move on it.
    still: Duration,
    state: &'a State,
    peer: &'a peer::Peer,
    transfer: Id16,
    wire: Wire,
    replies: Replies,
    moved: watch::Sender<u64>,
    first: bool,
}

#[cfg(feature = "iroh")]
impl Link for IrohDirect<'_> {
    async fn send(&mut self, n: u64, bytes: Vec<u8>) -> Result<Route, Error> {
        let transfer = self.transfer;
        let first = std::mem::take(&mut self.first);
        let length = bytes.len() as u64;
        let moved = self.moved.subscribe();
        let bytes = Leaving::new(bytes, &self.moved);
        let attempt = async {
            let links = self.wire.links().await?;
            let transport = links.iroh();
            let transport =
                transport.ok_or(Error::Iroh("iroh did not open the endpoint".into()))?;
            let addr = net::addr(self.state, &self.peer.node)?;
            let header = ObjectHeader {
                transfer_id: transfer,
                n,
                length,
                ..ObjectHeader::default()
            };
            let sent = transport.send_object_within(addr, &header, bytes, self.still);
            let path = sent.await.map_err(|e| Error::Iroh(e.to_string()))?.path;
            let relayed = matches!(path, PathKind::Relay);
            links.moved.sent(self.peer.prekey.identity, length, relayed);
            Ok::<_, Error>(path)
        };
        let result = if first {
            connected(attempt, moved).await
        } else {
            attempt.await
        };
        Ok(route_of(result?))
    }
    async fn restart(&mut self) {
        self.first = true;
    }
    async fn reply(&mut self, limit: Duration) -> Option<Vec<u8>> {
        self.replies.next(limit).await
    }
}

pub(crate) struct RelayPipe {
    target: pipe::Target,
    transfer: Id16,
    wire: Wire,
    replies: Replies,
    moved: watch::Sender<u64>,
}

impl RelayPipe {
    pub(crate) fn new(
        target: pipe::Target,
        transfer: Id16,
        wire: Wire,
        replies: Replies,
        moved: watch::Sender<u64>,
    ) -> Self {
        Self {
            target,
            transfer,
            wire,
            replies,
            moved,
        }
    }
}

impl Link for RelayPipe {
    async fn send(&mut self, n: u64, bytes: Vec<u8>) -> Result<Route, Error> {
        let links = self.wire.links().await?;
        let to = links.pipe_to(&self.target);
        let to = to.ok_or(Error::Relay(hf_transport_relay::ClientError::Closed))?;
        let length = bytes.len() as u64;
        let pipe::Target {
            mailbox,
            token,
            identity,
            ..
        } = &self.target;
        let body = Leaving {
            marks_end: true,
            ..Leaving::new(bytes, &self.moved)
        };
        let sent = to.send_object(mailbox, &self.transfer, n, token, length, body);
        let sent = sent.await;
        // Only this `PUT`'s wait is longer. Put back untold: a failed `PUT` is no movement.
        self.moved.send_if_modified(|told| {
            *told = length;
            false
        });
        sent?;
        links.moved.sent(*identity, length, true);
        Ok(RELAY_ROUTE)
    }
    async fn restart(&mut self) {}
    async fn reply(&mut self, limit: Duration) -> Option<Vec<u8>> {
        self.replies.next(limit).await
    }
}

#[cfg(feature = "iroh")]
fn route_of(kind: PathKind) -> Route {
    match kind {
        PathKind::Direct => route("direct", "direct path"),
        PathKind::Relay => route("relay", "through the iroh relay"),
    }
}

#[cfg(all(test, feature = "iroh"))]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// An attempt that connects in `connect` seconds and then moves a byte every 5 s, four times.
    async fn first_object(connect: u64) -> Result<(), Error> {
        let moved = watch::Sender::new(0);
        let attempt = async {
            tokio::time::sleep(Duration::from_secs(connect)).await;
            for byte in 1..=4 {
                moved.send_replace(byte);
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
            Ok(())
        };
        connected(attempt, moved.subscribe()).await
    }

    #[tokio::test(start_paused = true)]
    async fn a_first_object_has_ten_seconds_to_connect_and_not_to_go() {
        first_object(8).await.unwrap();
        assert!(first_object(12).await.is_err());
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod leaving_tests {
    use super::*;

    #[tokio::test]
    async fn only_a_relay_object_says_that_all_of_it_left() {
        for marks_end in [false, true] {
            let moved = watch::Sender::new(0);
            let mut leaving = Leaving {
                marks_end,
                ..Leaving::new(vec![0; 3], &moved)
            };
            tokio::io::copy(&mut leaving, &mut tokio::io::sink())
                .await
                .unwrap();
            let said = if marks_end { ALL_LEFT } else { 3 };
            assert_eq!(*moved.borrow(), said);
        }
    }
}
