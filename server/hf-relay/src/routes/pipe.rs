//! `PUT` and `GET /v1/pipe/{mailbox}/{transfer}/{n}` (§8.6): one object from sender to receiver through
//! the relay, streamed through a bounded channel, never stored.

pub mod hub;

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Request, State as AxumState};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::put;
use futures_util::StreamExt;
use hf_proto::Error;
use hf_proto::common::{Hash32, Id16};
use hf_proto::envelope::chunk::object_max;
use hf_proto::relay::{PipeOffer, QuotaStatusHeader, Route, parse_hash_header};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};
use tokio::time::timeout;

use self::hub::{Arrival, Chunk, GetWait, Key, PutArrival};
use super::{ClientIp, owner};
use crate::error::ApiError;
use crate::limits::ConnectionGuard;
use crate::quota::Payer;
use crate::state::State;

/// Pieces in flight per pair; with [`PIECE`] this is the 1 MiB of RAM a pair may hold (§8.6 rule 5).
const IN_FLIGHT: usize = 16;
const PIECE: usize = 64 * 1024;

/// The route.
pub fn routes() -> Router<Arc<State>> {
    Router::new().route(
        "/v1/pipe/{mailbox}/{transfer}/{n}",
        put(put_object).get(get_object),
    )
}

fn key(req: &Request) -> Result<Key, ApiError> {
    match Route::parse(&super::request_target(req)) {
        Ok(Route::Pipe(mailbox, transfer, n)) => Ok((mailbox, transfer, n)),
        _ => Err(Error::NotFound.into()),
    }
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

fn status_header(response: &mut Response, status: &QuotaStatusHeader) {
    if let Ok(v) = status.format().parse() {
        response.headers_mut().insert("hf-quota-status", v);
    }
}

fn quota_error(code: Error, status: &QuotaStatusHeader, now: u64) -> Response {
    let mut e = ApiError::from(code);
    if code == Error::QuotaExceeded {
        e.retry_after = Some(status.resets.saturating_sub(now));
    }
    let mut response = e.into_response();
    status_header(&mut response, status);
    response
}

async fn put_object(AxumState(state): AxumState<Arc<State>>, req: Request) -> Response {
    put_inner(&state, req).await.unwrap_or_else(|r| r)
}

/// What a `PUT` was admitted with.
struct Admitted {
    length: u64,
    token: Hash32,
    prefix: [u8; 16],
}

/// Everything a `PUT` is judged on before its body is read (§8.6 rules 1 to 3).
fn admit_put(state: &State, req: &Request, key: &Key) -> Result<Admitted, Response> {
    let headers = req.headers();
    let token = super::request_hash(headers)
        .ok_or_else(|| ApiError::from(Error::NotFound).into_response())?;
    let waiting = state.hub.waiting_get(key);
    let known = state.token_live(&key.0, &token)
        || waiting.as_ref().is_some_and(|(h, _)| *h == Some(token))
        || state.woken.recent(&key.0, &token, state.clock.now());
    if !known {
        return Err(ApiError::from(Error::NotFound).into_response());
    }
    let length = header_str(headers, "content-length")
        .and_then(|l| l.parse::<u64>().ok())
        .ok_or_else(|| ApiError::from(Error::BadRequest).into_response())?;
    let max = match state.config.limits.pipe_object_max {
        m if m > 0 && state.config.dev => m,
        _ => object_max(key.2),
    };
    if length > max {
        return Err(ApiError::from(Error::TooLarge).into_response());
    }
    let now = state.clock.now();
    let (_, prefix) = ip_prefix(state, req, now)?;
    // Without a waiting `GET`, an offline receiver's payer is only known at the meeting.
    let provisional = waiting
        .map(|(_, p)| p)
        .or_else(|| state.is_live(&key.0).then(|| Payer::free(key.0)));
    if let Some(Err((code, status))) =
        provisional.map(|p| state.quota.check(&p, key.1, key.2, length, now))
    {
        return Err(quota_error(code, &status, now));
    }
    Ok(Admitted {
        length,
        token,
        prefix,
    })
}

/// The client's IP and the tag of its prefix, the same as the other per-IP limits use.
fn ip_prefix(state: &State, req: &Request, now: u64) -> Result<(IpAddr, [u8; 16]), Response> {
    req.extensions()
        .get::<ClientIp>()
        .and_then(|c| Some((c.0, state.limits.ip_tag(c.0, now).ok()?)))
        .ok_or_else(|| ApiError::from(Error::Internal).into_response())
}

/// The place of a pair among those that move bytes at once (`max_pipes`), and in its sender's share.
type Place = Arc<(OwnedSemaphorePermit, ConnectionGuard)>;

/// Bytes on their way to the `GET`. Each piece holds the place of its pair, so that the place is free only
/// when all of them are, also those that wait in the connection of a `GET` that does not read.
struct Piece(Vec<u8>, #[allow(dead_code)] Place);

impl AsRef<[u8]> for Piece {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

/// Everything a pair needs before its bytes move: a place, or `rate-limited`, which the sender tries again
/// later, and then the quota, so that a pair refused for lack of a place is not charged.
fn begin(
    state: &State,
    payer: &Payer,
    object: (Id16, u64, u64),
    prefix: [u8; 16],
) -> Result<Place, Response> {
    let place = (state.pipe_places.clone().try_acquire_owned())
        .map_err(|_| Error::RateLimited)
        .and_then(|permit| Ok((permit, state.limits.open_pipe(prefix)?)))
        .map_err(|e| ApiError::from(e).into_response())?;
    let now = state.clock.now();
    match state.quota.charge(payer, object, prefix, now) {
        Ok(_) => Ok(Arc::new(place)),
        Err((code, status)) => Err(quota_error(code, &status, now)),
    }
}

/// Longest a refused body is read for.
const DRAIN_TIME: Duration = Duration::from_mins(1);
/// Refused bodies being read at once.
static DRAINS: Semaphore = Semaphore::const_new(8);

/// A sender over quota may still be writing: closing on it resets the connection and the `429` is lost.
/// So its body is read and dropped, never charged, while the answer goes out. Only so many at once: above
/// that the sender gets the reset.
fn refuse(state: &State, response: Response, body: Body) -> Response {
    if response.status() == StatusCode::TOO_MANY_REQUESTS
        && let Ok(permit) = DRAINS.try_acquire()
    {
        let idle = Duration::from_secs(state.config.timing.send_secs);
        tokio::spawn(async move {
            _ = timeout(DRAIN_TIME, discard(body, object_max(1), idle)).await;
            drop(permit);
        });
    }
    response
}

/// Reads and drops at most `max` bytes of `body`, whatever it says its length is.
async fn discard(body: Body, max: u64, idle: Duration) {
    let mut stream = body.into_data_stream();
    let mut left = max;
    while left > 0
        && let Ok(Some(Ok(bytes))) = timeout(idle, stream.next()).await
    {
        left = left.saturating_sub(bytes.len() as u64);
    }
}

async fn put_inner(state: &Arc<State>, req: Request) -> Result<Response, Response> {
    let key = key(&req).map_err(IntoResponse::into_response)?;
    let Admitted {
        length,
        token,
        prefix,
    } = match admit_put(state, &req, &key) {
        Ok(admitted) => admitted,
        Err(response) => return Err(refuse(state, response, req.into_body())),
    };
    let fail = |e: Error| ApiError::from(e).into_response();
    let (tx, payer) = match state.hub.arrive_put(key, length, token).map_err(fail)? {
        PutArrival::Get(g) => {
            _ = g.length.send(length);
            (g.tx, g.payer)
        }
        PutArrival::Waiting(_waiting, accepted) => {
            let offer = PipeOffer {
                transfer: key.1,
                n: key.2,
                length,
                token_hash: token,
                ..PipeOffer::default()
            };
            // The waiter is in the hub before the connection is looked up, and a connection is the
            // live one before it reads the hub: whichever comes second finds the other.
            let conn = state.live_connection(&key.0);
            if conn.is_some_and(|conn| state.hub.mark_offered(&key, conn)) {
                _ = state.offer(&key.0, offer);
            }
            let wait = Duration::from_secs(state.config.limits.pipe_wait_secs);
            let Ok(Ok(accept)) = timeout(wait, accepted).await else {
                return Err(fail(Error::NotConnected));
            };
            accept
        }
    };
    // The object is charged only now that its bytes will move.
    let place = match begin(state, &payer, (key.1, key.2, length), prefix) {
        Ok(place) => place,
        Err(response) => {
            _ = tx.try_send(cut("refused"));
            return Err(refuse(state, response, req.into_body()));
        }
    };
    let moved = pump(state, req.into_body(), (tx, place), length, token).await;
    moved.map_err(fail)?;
    let mut response = StatusCode::OK.into_response();
    status_header(
        &mut response,
        &state.quota.status(&payer, state.clock.now()),
    );
    Ok(response)
}

fn cut(e: &str) -> Chunk {
    Err(std::io::Error::other(e.to_owned()))
}

/// Streams `body` into `tx` in pieces of at most [`PIECE`] bytes, taking the bytes from the bucket
/// of `token`, and returns once the `GET` side has taken the last piece (or ended). A sender silent for `send_secs`
/// ends the pipe, and so does a `GET` that leaves or takes no piece for as long.
async fn pump(
    state: &State,
    body: Body,
    (tx, place): (mpsc::Sender<Chunk>, Place),
    length: u64,
    token: Hash32,
) -> Result<(), Error> {
    let rate = state.pipes.guard(token);
    let idle = Duration::from_secs(state.config.timing.send_secs);
    let mut stream = body.into_data_stream();
    let mut sent = 0u64;
    loop {
        // The body is polled first: after its last byte, a `GET` that is done is not a failure.
        let item = tokio::select! {
            biased;
            item = timeout(idle, stream.next()) => item,
            () = tx.closed(), if sent < length => return Err(Error::PeerGone),
        };
        let Ok(item) = item else {
            _ = tx.try_send(cut("sender silent"));
            return Err(Error::BadRequest);
        };
        let Some(item) = item else { break };
        let Ok(bytes) = item else {
            _ = tx.try_send(cut("sender failed"));
            return Err(Error::BadRequest);
        };
        sent += bytes.len() as u64;
        if sent > length {
            _ = tx.try_send(cut("too long"));
            return Err(Error::BadRequest);
        }
        for piece in bytes.chunks(PIECE) {
            let n = piece.len() as u64;
            rate.take(n).await;
            let piece = Bytes::from_owner(Piece(piece.to_vec(), place.clone()));
            let sent_on = timeout(idle, tx.send(Ok(piece))).await;
            sent_on.ok().and_then(Result::ok).ok_or(Error::PeerGone)?;
            state.counters.add_pipe(n);
        }
    }
    if sent != length {
        _ = tx.try_send(cut("too short"));
        return Err(Error::BadRequest);
    }
    drain(&tx, idle).await
}

/// Waits for the `GET` to take what is queued, each piece within `idle`; a `GET` that already finished has
/// dropped its end.
async fn drain(tx: &mpsc::Sender<Chunk>, idle: Duration) -> Result<(), Error> {
    for free in 1..=IN_FLIGHT {
        let taken = timeout(idle, tx.reserve_many(free)).await;
        if taken.map_err(|_| Error::PeerGone)?.is_err() {
            break;
        }
    }
    Ok(())
}

async fn get_object(AxumState(state): AxumState<Arc<State>>, req: Request) -> Response {
    get_inner(&state, req).await.unwrap_or_else(|r| r)
}

async fn get_inner(state: &Arc<State>, req: Request) -> Result<Response, Response> {
    let key = key(&req).map_err(IntoResponse::into_response)?;
    let fail = |e: ApiError| e.into_response();
    owner::authenticate_pipe_get(state, req.uri(), req.headers(), &key.0).map_err(fail)?;
    let headers = req.headers();
    let token_hash = match header_str(headers, "hf-token-hash") {
        Some(v) => Some(parse_hash_header(v).map_err(|e| fail(e.into()))?),
        None => None,
    };
    let now = state.clock.now();
    let (ip, prefix) = ip_prefix(state, &req, now)?;
    let payer = Payer::free(key.0).with_ip(ip, prefix);
    let (tx, rx) = mpsc::channel(IN_FLIGHT);
    let (length_tx, length_rx) = tokio::sync::oneshot::channel();
    let shown = payer.clone();
    let wait = Duration::from_secs(state.config.limits.pipe_wait_secs);
    let own = tx.clone();
    let arrival = state
        .hub
        .arrive_get(key, |id| {
            GetWait::new(id, token_hash, payer.clone(), own, length_tx)
        })
        .map_err(|e| fail(e.into()))?;
    let length = match arrival {
        Arrival::Put(put) => put.accept.send((tx, payer)).map(|()| put.length).ok(),
        Arrival::Waiting(_waiting) => timeout(wait, length_rx).await.ok().and_then(Result::ok),
    };
    let length = length.ok_or_else(|| fail(Error::NotFound.into()))?;
    Ok(object_response(
        rx,
        length,
        &state.quota.status(&shown, now),
    ))
}

fn object_response(rx: mpsc::Receiver<Chunk>, length: u64, status: &QuotaStatusHeader) -> Response {
    let stream =
        futures_util::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|c| (c, rx)) });
    let mut response = Response::new(Body::from_stream(stream));
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_LENGTH, length.into());
    headers.insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("application/octet-stream"),
    );
    status_header(&mut response, status);
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    // Over HTTP the framing already ends the body at its declared length, so only this can be endless.
    #[tokio::test]
    async fn a_refused_body_that_never_ends_is_cut_by_bytes() {
        let piece = || Ok::<_, std::io::Error>(Bytes::from_static(&[0; 1024]));
        let endless = Body::from_stream(futures_util::stream::repeat_with(piece));
        let cut = discard(endless, 1 << 20, Duration::from_secs(1));
        assert!(timeout(Duration::from_secs(5), cut).await.is_ok());
    }
}
