//! Object framing on a stream: one CBOR `object-header` (at most 256 bytes) and exactly `length` bytes.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use hf_proto::envelope::chunk::ObjectHeader;
use iroh::EndpointId;
use iroh::endpoint::{Connection, Path, PathList, RecvStream, SendStream, VarInt};
use n0_future::{Stream, StreamExt};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio::time::timeout;

use crate::Error;
use crate::greet::{Greetings, is_greeting};
use crate::still::moving;

const HEADER_MAX: usize = 256;
const BUF: usize = 64 * 1024;

/// Error code sent when a stream outlives one of the timeouts.
pub(crate) const TIMEOUT_CODE: u32 = 3;

#[cfg(not(test))]
const HEADER_TIMEOUT: Duration = Duration::from_secs(10);
#[cfg(test)]
const HEADER_TIMEOUT: Duration = Duration::from_millis(200);

#[cfg(not(test))]
const BODY_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
#[cfg(test)]
const BODY_IDLE_TIMEOUT: Duration = Duration::from_millis(300);

/// The kind of path a connection was using. No address or identifier is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathKind {
    /// A direct IP path (UDP, IPv4 or IPv6).
    Direct,
    /// Through our `iroh-relay`.
    Relay,
}

/// Objects and bytes moved per path kind, without identifiers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PathStats {
    /// Objects moved on direct paths.
    pub direct_objects: u64,
    /// Bytes moved on direct paths.
    pub direct_bytes: u64,
    /// Objects moved through the relay.
    pub relay_objects: u64,
    /// Bytes moved through the relay.
    pub relay_bytes: u64,
}

#[derive(Debug, Default)]
pub(crate) struct Counters {
    direct_objects: AtomicU64,
    direct_bytes: AtomicU64,
    relay_objects: AtomicU64,
    relay_bytes: AtomicU64,
}

impl Counters {
    pub(crate) fn add(&self, path: PathKind, bytes: u64) {
        let (o, b) = match path {
            PathKind::Direct => (&self.direct_objects, &self.direct_bytes),
            PathKind::Relay => (&self.relay_objects, &self.relay_bytes),
        };
        o.fetch_add(1, Ordering::Relaxed);
        b.fetch_add(bytes, Ordering::Relaxed);
    }

    pub(crate) fn snapshot(&self) -> PathStats {
        PathStats {
            direct_objects: self.direct_objects.load(Ordering::Relaxed),
            direct_bytes: self.direct_bytes.load(Ordering::Relaxed),
            relay_objects: self.relay_objects.load(Ordering::Relaxed),
            relay_bytes: self.relay_bytes.load(Ordering::Relaxed),
        }
    }
}

/// What a sent object took.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SentObject {
    /// The path selected when the object was finished.
    pub path: PathKind,
    /// Object bytes sent, without the header.
    pub bytes: u64,
}

/// The kind of a path, or `None` for a transport that is neither IP nor relay.
fn path_kind(path: &Path<'_>) -> Option<PathKind> {
    if path.is_ip() {
        Some(PathKind::Direct)
    } else if path.is_relay() {
        Some(PathKind::Relay)
    } else {
        None
    }
}

fn is_selected(path: &Path<'_>) -> bool {
    path.is_selected()
}

/// Decides the kind from one snapshot: the selected path, then the only listed kind, then the path
/// that carried the most bytes. `None` while the list is empty or mixed without traffic.
fn kind_of(paths: &PathList<'_>) -> Option<PathKind> {
    if let Some(selected) = paths.iter().find(is_selected) {
        return path_kind(&selected);
    }
    if paths.is_empty() {
        return None;
    }
    if paths.iter().all(|p| p.is_ip()) {
        return Some(PathKind::Direct);
    }
    if paths.iter().all(|p| p.is_relay()) {
        return Some(PathKind::Relay);
    }
    paths
        .iter()
        .filter_map(|p| path_kind(&p).map(|k| (p.stats(), k)))
        .map(|(s, k)| (s.udp_tx.bytes + s.udp_rx.bytes, k))
        .max_by_key(|(bytes, _)| *bytes)
        .filter(|(bytes, _)| *bytes > 0)
        .map(|(_, k)| k)
}

/// The path the connection is using now, or `before` when it tells none, as one that is ending may; relay when
/// there is neither: it is only counted, and an object does not wait for it.
fn current_path(conn: &Connection, before: Option<PathKind>) -> PathKind {
    let now = kind_of(&conn.paths());
    now.or(before).unwrap_or(PathKind::Relay)
}

fn stream_err(e: impl std::fmt::Display) -> Error {
    Error::Stream(e.to_string())
}

/// Writes header and exactly `header.length` bytes of `reader`, then finishes the stream and waits until the
/// peer has taken it all; `Timeout` once nothing moves for `still`.
pub(crate) async fn write_object(
    conn: &Connection,
    header: &ObjectHeader,
    mut reader: impl AsyncRead + Unpin,
    still: Duration,
) -> Result<SentObject, Error> {
    let bytes = header.encode();
    ObjectHeader::decode(&bytes).map_err(Error::Header)?;
    let opened = moving(conn, still, conn.open_uni()).await?;
    let mut send: SendStream = opened.map_err(stream_err)?;
    let written = moving(conn, still, send.write_all(&bytes)).await?;
    written.map_err(stream_err)?;
    let mut buf = vec![0u8; BUF];
    let mut left = header.length;
    while left > 0 {
        let want = usize::try_from(left).unwrap_or(BUF).min(BUF);
        let n = reader.read(&mut buf[..want]).await.map_err(stream_err)?;
        if n == 0 {
            return Err(Error::Length);
        }
        let written = moving(conn, still, send.write_all(&buf[..n])).await?;
        written.map_err(stream_err)?;
        left -= n as u64;
    }
    let before = kind_of(&conn.paths());
    send.finish().map_err(stream_err)?;
    // A receiver that gave up waiting has not taken it. Any other stop is a drop on purpose.
    let stopped = moving(conn, still, send.stopped()).await?;
    let stopped = stopped.map_err(stream_err)?;
    if stopped == Some(VarInt::from_u32(TIMEOUT_CODE)) {
        return Err(Error::Timeout);
    }
    Ok(SentObject {
        path: current_path(conn, before),
        bytes: header.length,
    })
}

/// An object whose header has been read; its bytes are still on the stream.
#[derive(Debug)]
pub struct IncomingObject {
    /// The node id of the sender.
    pub peer: EndpointId,
    /// The validated header (index and length within §6.1 limits).
    pub header: ObjectHeader,
    conn: Connection,
    pub(crate) recv: RecvStream,
    pub(crate) counters: Arc<Counters>,
}

impl IncomingObject {
    /// Copies the body into `out` in 64 KiB steps, so memory stays bounded.
    ///
    /// # Errors
    /// `Length` when the stream carries fewer or more bytes than the header declares; `Timeout` when 30 s
    /// pass without a byte.
    pub async fn copy_to(self, out: &mut (impl AsyncWrite + Unpin)) -> Result<u64, Error> {
        self.copy_telling(out).await.map(|(length, _)| length)
    }

    /// [`IncomingObject::copy_to`], and the path in use once all of it came.
    ///
    /// # Errors
    /// Those of [`IncomingObject::copy_to`].
    pub async fn copy_telling(
        mut self,
        out: &mut (impl AsyncWrite + Unpin),
    ) -> Result<(u64, PathKind), Error> {
        let before = kind_of(&self.conn.paths());
        let mut buf = vec![0u8; BUF];
        let mut left = self.header.length;
        while left > 0 {
            let want = usize::try_from(left).unwrap_or(BUF).min(BUF);
            match read_idle(&mut self.recv, &mut buf[..want]).await? {
                Some(n) if n > 0 => {
                    out.write_all(&buf[..n]).await.map_err(stream_err)?;
                    left -= n as u64;
                }
                _ => return Err(Error::Length),
            }
        }
        if read_idle(&mut self.recv, &mut buf[..1]).await?.is_some() {
            return Err(Error::Length);
        }
        let path = current_path(&self.conn, before);
        self.counters.add(path, self.header.length);
        Ok((self.header.length, path))
    }
}

/// The whole body of a small object of `length` bytes.
pub(crate) async fn read_exact(recv: &mut RecvStream, length: u64) -> Result<Vec<u8>, Error> {
    let mut body = vec![0u8; usize::try_from(length).map_err(|_| Error::Length)?];
    match timeout(BODY_IDLE_TIMEOUT, recv.read_exact(&mut body)).await {
        Ok(read) => read.map(|()| body).map_err(stream_err),
        Err(_) => Err(Error::Timeout),
    }
}

async fn read_idle(recv: &mut RecvStream, buf: &mut [u8]) -> Result<Option<usize>, Error> {
    match timeout(BODY_IDLE_TIMEOUT, recv.read(buf)).await {
        Ok(Ok(n)) => Ok(n),
        Ok(Err(e)) => Err(stream_err(e)),
        Err(_) => {
            let _ = recv.stop(VarInt::from_u32(TIMEOUT_CODE));
            Err(Error::Timeout)
        }
    }
}

/// Reads one CBOR item of at most 256 bytes from the start of a stream, byte by byte so that nothing of the
/// body is consumed.
async fn read_header(recv: &mut RecvStream) -> Result<ObjectHeader, Error> {
    if let Ok(result) = timeout(HEADER_TIMEOUT, read_header_inner(recv)).await {
        result
    } else {
        let _ = recv.stop(VarInt::from_u32(TIMEOUT_CODE));
        Err(Error::Timeout)
    }
}

async fn read_header_inner(recv: &mut RecvStream) -> Result<ObjectHeader, Error> {
    let mut buf = Vec::with_capacity(64);
    let mut byte = [0u8; 1];
    while buf.len() < HEADER_MAX {
        match recv.read(&mut byte).await.map_err(stream_err)? {
            Some(1) => buf.push(byte[0]),
            _ => return Err(Error::Length),
        }
        if minicbor::decode::Decoder::new(&buf).skip().is_ok() {
            return ObjectHeader::decode(&buf).map_err(Error::Header);
        }
    }
    Err(Error::Header(hf_proto::Error::TooLarge))
}

/// How long a connection may have no path before it is closed.
const PATHLESS: Duration = Duration::from_secs(1);

/// Whether `conn` has a path: iroh takes the last one off one of two that crossed now and then, and what is
/// written there waits for the idle timeout.
pub(crate) fn usable(conn: &Connection) -> bool {
    conn.close_reason().is_none() && !conn.paths().is_empty()
}

/// `true` once what `empty` last said has been that there is no path for [`PATHLESS`]; `false` at its end.
async fn pathless(mut empty: impl Stream<Item = bool> + Unpin) -> bool {
    let mut limit = Duration::MAX;
    loop {
        limit = match timeout(limit, empty.next()).await {
            Ok(Some(true)) => PATHLESS,
            Ok(Some(false)) => Duration::MAX,
            Ok(None) => return false,
            Err(_) => return true,
        }
    }
}

/// Reads every object of `conn` until it is closed: by either side, or here once it has no path.
pub(crate) async fn serve(
    conn: Connection,
    tx: mpsc::Sender<IncomingObject>,
    counters: Arc<Counters>,
    greetings: Arc<Greetings>,
) {
    let watched = conn.clone();
    let watch = async {
        if pathless(watched.paths_stream().map(|paths| paths.is_empty())).await {
            watched.close(VarInt::from_u32(TIMEOUT_CODE), b"no path");
        }
    };
    tokio::join!(read_all(conn, tx, counters, greetings), watch);
}

/// Reads the streams one after another, so objects are handed over in the order they were pushed: a
/// task per stream could hand a later chunk over before its head.
async fn read_all(
    conn: Connection,
    tx: mpsc::Sender<IncomingObject>,
    counters: Arc<Counters>,
    greetings: Arc<Greetings>,
) {
    let peer = conn.remote_id();
    greetings.greet(conn.clone());
    let mut greeted = false;
    while let Ok(mut recv) = conn.accept_uni().await {
        let header = match read_header(&mut recv).await {
            Ok(header) => header,
            Err(Error::Timeout) => continue,
            Err(_) => {
                conn.close(VarInt::from_u32(2), b"bad object header");
                return;
            }
        };
        if is_greeting(&header) {
            // One on each connection: any other is dropped unread.
            if !std::mem::replace(&mut greeted, true) {
                greetings.hear(peer, header.length, recv);
            }
            continue;
        }
        let object = IncomingObject {
            peer,
            header,
            conn: conn.clone(),
            recv,
            counters: counters.clone(),
        };
        if tx.send(object).await.is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use n0_future::stream::{iter, pending};
    use tokio::time::{Instant, sleep};

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn only_a_connection_left_with_no_path_is_given_up() {
        let said = |list: &[bool]| Box::pin(iter(list.to_vec()).chain(pending()));
        let start = Instant::now();
        assert!(pathless(said(&[false, true])).await);
        assert_eq!(start.elapsed(), PATHLESS);
        // Another path came, or it was closed.
        let long = timeout(PATHLESS * 100, pathless(said(&[true, false])));
        assert!(long.await.is_err());
        assert!(!pathless(iter([true])).await);
        // Each time it is counted anew.
        let slow = iter([true, false, true]).then(|empty| async move {
            sleep(PATHLESS / 2).await;
            empty
        });
        let start = Instant::now();
        assert!(pathless(Box::pin(slow.chain(pending()))).await);
        assert_eq!(start.elapsed(), PATHLESS / 2 * 3 + PATHLESS);
    }
}
