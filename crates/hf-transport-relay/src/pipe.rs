//! The relay pipe (§8.6): one object streamed from a sender to the receiver, in pieces, never held whole.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use futures_util::stream::unfold;
use hf_crypto::ids;
use hf_proto::common::{Hash32, Id16};
use hf_proto::envelope::chunk::object_max;
use hf_proto::relay::{QuotaStatusHeader, Route, format_hash_header};
use reqwest::Body;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::watch;

use crate::core::{Core, put_silence};
use crate::error::ClientError;

/// Bytes read from the caller's reader at a time.
const PIECE: usize = 64 * 1024;

/// How many times the silence limit a `PUT` waits for its answer once its whole body is handed over:
/// nothing moves here while the last bytes cross to a slow receiver. So long is safe: the relay answers
/// when a receiver stops (its `send_secs`), and TCP closes a dead connection (keepalive, and on Linux and
/// Android a user timeout, both `reqwest` defaults). `hf-core`'s queue waits as long.
pub const ANSWER_FACTOR: u32 = 8;

/// How long the answer to the `GET` of an offered object may take before the relay is asked something else.
const LATE: Duration = Duration::from_secs(5);

/// What a received object came with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Received {
    /// Bytes written.
    pub length: u64,
    /// The `HF-Quota-Status` of the answer.
    pub quota: Option<QuotaStatusHeader>,
}

struct Feed<R> {
    reader: R,
    left: u64,
    failed: Arc<AtomicBool>,
    /// Told at every read whether that was the last of the body.
    moving: watch::Sender<bool>,
}

/// The request body: exactly `length` bytes of `reader`, `PIECE` at a time.
fn body<R: AsyncRead + Send + Unpin + 'static>(
    reader: R,
    length: u64,
    failed: Arc<AtomicBool>,
    moving: watch::Sender<bool>,
) -> Body {
    let feed = Feed {
        reader,
        left: length,
        failed,
        moving,
    };
    Body::wrap_stream(unfold(feed, |mut f| async move {
        if f.left == 0 {
            return None;
        }
        let mut buf = vec![0u8; usize::try_from(f.left).unwrap_or(PIECE).min(PIECE)];
        match f.reader.read(&mut buf).await {
            Ok(n) if n > 0 => {
                buf.truncate(n);
                f.left -= n as u64;
                f.moving.send_replace(f.left == 0);
                Some((Ok::<_, std::io::Error>(buf), f))
            }
            _ => {
                f.failed.store(true, Ordering::Relaxed);
                Some((Err(std::io::Error::other("object reader")), f))
            }
        }
    }))
}

impl Core {
    /// `PUT` of object `n` of `transfer` into `mailbox`'s pipe, `length` bytes from `reader`.
    pub(crate) async fn send_object<R: AsyncRead + Send + Unpin + 'static>(
        &self,
        target: (Id16, Id16, u64),
        token: &[u8; 16],
        length: u64,
        reader: R,
    ) -> Result<Option<QuotaStatusHeader>, ClientError> {
        let (mailbox, transfer, n) = target;
        let failed = Arc::new(AtomicBool::new(false));
        let (moving, moved) = watch::channel(false);
        let relay_token = ids::relay_token(token);
        let req = self
            .put()
            .put(self.url(&Route::Pipe(mailbox, transfer, n)))
            .header("HF-Token", format_hash_header(&relay_token))
            .header(reqwest::header::CONTENT_LENGTH, length)
            .body(body(reader, length, failed.clone(), moving));
        let answer = async {
            let resp = match req.send().await {
                Ok(r) => r,
                Err(_) if failed.load(Ordering::Relaxed) => return Err(ClientError::Object),
                Err(e) => return Err(e.into()),
            };
            if resp.status().is_success() {
                Ok(crate::http::quota_status(resp.headers()))
            } else {
                Err(self.failure(resp).await.0)
            }
        };
        unless_silent(answer, moved, put_silence())
            .await
            .unwrap_or(Err(ClientError::Transport))
    }

    /// `GET` of object `n` of `transfer` from this device's own mailbox, written to `out`.
    pub(crate) async fn recv_object<W: AsyncWrite + Unpin>(
        &self,
        transfer: &Id16,
        n: u64,
        sender: Option<Hash32>,
        out: &mut W,
    ) -> Result<Received, ClientError> {
        let route = Route::Pipe(
            ids::mailbox_id(&hf_crypto::keys::Signer::public(&self.keys.mailbox)),
            *transfer,
            n,
        );
        // A second try when the relay says our clock is off: the answer carries its time.
        for attempt in 0..2 {
            let mut req = self.owner(self.http().get(self.url(&route)), "GET", &route);
            if let Some(h) = sender {
                req = req.header("HF-Token-Hash", format_hash_header(&h));
            }
            let resp = tokio::select! {
                biased;
                resp = req.send() => resp?,
                () = self.gone(), if sender.is_none() => {
                    return Err(ClientError::Relay {
                        code: hf_proto::Error::NotFound,
                        retry_after: None,
                        quota: None,
                    });
                }
            };
            if resp.status().is_success() {
                return stream_out(resp, object_max(n), out).await;
            }
            let (error, retry) = self.failure(resp).await;
            if !retry || attempt == 1 {
                return Err(error);
            }
        }
        Err(ClientError::Protocol)
    }

    /// Ends once an offered object is not at the relay any more: its `PUT` was there before the offer, so the
    /// `GET` is answered at once, or waits in vain for the relay's limit. A slow network looks the same, but
    /// also holds back the answer to what is asked [`LATE`] after the `GET`.
    async fn gone(&self) {
        loop {
            tokio::time::sleep(LATE).await;
            if self.capabilities().await.is_ok() {
                return;
            }
        }
    }
}

/// What `sending` ends with, or `None` when `limit` passes without `moved` changing. Once `moved` says the
/// body is read whole, it moves no more and the limit is [`ANSWER_FACTOR`] times as long.
async fn unless_silent<T>(
    sending: impl Future<Output = T>,
    mut moved: watch::Receiver<bool>,
    limit: Duration,
) -> Option<T> {
    tokio::pin!(sending);
    loop {
        let factor = if *moved.borrow() { ANSWER_FACTOR } else { 1 };
        tokio::select! {
            biased;
            done = &mut sending => return Some(done),
            Ok(()) = moved.changed() => {}
            () = tokio::time::sleep(limit * factor) => return None,
        }
    }
}

async fn stream_out<W: AsyncWrite + Unpin>(
    mut resp: reqwest::Response,
    max: u64,
    out: &mut W,
) -> Result<Received, ClientError> {
    let quota = crate::http::quota_status(resp.headers());
    // §6.1: a declared length above the maximum of the object is refused before reading its bytes.
    let expected = resp.content_length();
    if expected.is_some_and(|d| d > max) {
        return Err(ClientError::Protocol);
    }
    let mut length = 0u64;
    while let Some(chunk) = resp.chunk().await? {
        length += chunk.len() as u64;
        // A streamed body has no declared length, so the §6.1 maximum is the only stop there is.
        if length > max || expected.is_some_and(|d| length > d) {
            return Err(ClientError::Protocol);
        }
        out.write_all(&chunk)
            .await
            .map_err(|_| ClientError::Object)?;
    }
    out.flush().await.map_err(|_| ClientError::Object)?;
    if expected.is_some_and(|d| length != d) {
        return Err(ClientError::Protocol);
    }
    Ok(Received { length, quota })
}

#[cfg(test)]
mod tests {
    use std::future::pending;

    use tokio::time::{Instant, sleep};

    use super::*;

    const LIMIT: Duration = Duration::from_millis(200);

    #[tokio::test(start_paused = true)]
    async fn silence_before_the_last_byte_is_cut_at_the_limit() {
        let (_moving, moved) = watch::channel(false);
        let cut = unless_silent(sleep(LIMIT * 2), moved, LIMIT).await;
        assert!(cut.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn after_the_last_byte_the_answer_has_longer_and_not_for_ever() {
        let (moving, moved) = watch::channel(false);
        moving.send_replace(true);
        // A body read whole is dropped with its sender, and what it said stays.
        drop(moving);
        let answered = unless_silent(sleep(LIMIT * 2), moved.clone(), LIMIT).await;
        assert!(answered.is_some());
        let start = Instant::now();
        let cut = unless_silent(pending::<()>(), moved, LIMIT).await;
        assert!(cut.is_none());
        assert!(start.elapsed() >= LIMIT * ANSWER_FACTOR);
    }
}
