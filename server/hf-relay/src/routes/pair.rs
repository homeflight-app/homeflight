//! `WS /v1/pair/code` and `WS /v1/pair/{nameplate}` (§8.14, §9.3): the rendezvous of pairing. It forwards
//! opaque binary messages between exactly two participants and never reads them.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Request, State as AxumState};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Router};
use hf_proto::Error;
use hf_proto::common::{Ext, Hash32};
use hf_proto::limits::{PAIRING_MESSAGE_MAX, SELF_WAKE_TOKEN_LIFE, WATCH_REQUEST_MAX};
use hf_proto::pairing::PairRelayFrame;
use hf_proto::relay::{Route, WatchCreated, WatchRequest};
use tokio::sync::mpsc::{OwnedPermit, Sender};
use tokio::time::{Instant, sleep_until};

use super::{ClientIp, READ_BUFFER, read_body, request_hash, request_target, send_ws};
use crate::error::ApiError;
use crate::limits::ConnectionGuard;
use crate::pairs::Seat;
use crate::places::{Place, Unproven};
use crate::push::push;
use crate::state::State;
use crate::watches::NewPairWatch;

type Held = (Place, ConnectionGuard);
/// How often a lone participant's failed pair watch may be tried again (§8.7 rule 3).
const RETRY_TICK: Duration = Duration::from_mins(1);

/// The longest, and the most messages, that are read of a participant once its channel ended.
const LEFT: Duration = Duration::from_secs(1);
const LEFT_MESSAGES: usize = 16;

/// The routes.
pub fn routes() -> Router<Arc<State>> {
    Router::new()
        .route("/v1/pair/code", get(code))
        .route("/v1/pair/{nameplate}/watch", post(watch))
        .route("/v1/pair/{nameplate}", get(join))
}

async fn watch(AxumState(state): AxumState<Arc<State>>, req: Request) -> Response {
    watch_inner(&state, req)
        .await
        .unwrap_or_else(IntoResponse::into_response)
}

async fn watch_inner(state: &Arc<State>, req: Request) -> Result<Response, ApiError> {
    let Ok(Route::PairWatch(nameplate)) = Route::parse(&request_target(&req)) else {
        return Err(Error::NotFound.into());
    };
    let hash = request_hash(req.headers()).ok_or(Error::NotFound)?;
    let ip = req
        .extensions()
        .get::<ClientIp>()
        .map(|c| c.0)
        .ok_or(Error::Internal)?;
    let body = read_body(state, req, WATCH_REQUEST_MAX).await?;
    let watch = WatchRequest::decode(&body)?;
    let token = watch.token.ok_or(Error::BadRequest)?;
    let now = state.clock.now();
    if watch.expires <= now {
        return Err(Error::Expired.into());
    }
    let expires = watch.expires.min(now + SELF_WAKE_TOKEN_LIFE);
    let id = state.watches.add_pair(
        NewPairWatch {
            nameplate,
            hash,
            token,
            notice: watch.notice,
            expires,
            ip: state.limits.ip_tag(ip, now)?,
            subscriber: state.limits.subscriber_tag(ip, now)?,
        },
        now,
    )?;
    let created = WatchCreated {
        id,
        expires,
        ..WatchCreated::default()
    };
    Ok((
        StatusCode::ACCEPTED,
        [(header::CONTENT_TYPE, "application/cbor")],
        created.encode(),
    )
        .into_response())
}

/// Fires the pair watch of `nameplate` through `hf-push` (§8.7 rule 3). It stays until a second
/// participant connects (§9.2 rule 6), so a failed push is tried again every 10 minutes while a lone
/// participant is connected. `skip` is the token hash of the connection: its holder is the inviter.
fn fire_pair(state: &Arc<State>, nameplate: &str, force: bool, skip: Option<&Hash32>) {
    let now = state.clock.now();
    let Some((id, request)) = state.watches.due_pair(nameplate, now, force, skip) else {
        return;
    };
    let Ok(permit) = state.push_permits.clone().try_acquire_owned() else {
        state.watches.untry(&id);
        return;
    };
    let state = state.clone();
    tokio::spawn(async move {
        _ = push(&state.config, &request).await;
        drop(permit);
    });
}

/// When the next retry of a lone invite participant's pair watch is due.
fn pair_tick(
    state: &Arc<State>,
    nameplate: &str,
    lone: bool,
    first: bool,
    skip: Option<&Hash32>,
) -> Instant {
    if !lone {
        return Instant::now();
    }
    fire_pair(state, nameplate, first, skip);
    Instant::now() + RETRY_TICK
}

/// A place for `ip`, once it is within its own limits, `check` among them: over them it takes nobody's.
fn admit(
    state: &State,
    ip: std::net::IpAddr,
    check: impl FnOnce() -> Result<(), Error>,
) -> Result<Held, Error> {
    let guard = state.limits.open_connection(ip, state.clock.now())?;
    check()?;
    Ok((state.connections.take(Unproven::Pairing)?, guard))
}

fn upgrade(
    ws: WebSocketUpgrade,
    state: Arc<State>,
    seat: Result<Seat, Error>,
    held: Held,
    watcher: Option<Hash32>,
) -> Response {
    let max = usize::try_from(PAIRING_MESSAGE_MAX).unwrap_or(65535);
    ws.max_message_size(max)
        .max_frame_size(max)
        .max_write_buffer_size(4 * max)
        .read_buffer_size(READ_BUFFER)
        .on_upgrade(move |socket| async move {
            let (mut place, _guard) = held;
            tokio::select! {
                // Another has the place: gone at once, and its seat too.
                () = place.lost() => {}
                () = session(socket, state, seat, watcher) => {}
            }
        })
}

fn life(state: &State) -> u64 {
    state.config.timing.pair_secs
}

async fn code(
    AxumState(state): AxumState<Arc<State>>,
    Extension(ClientIp(ip)): Extension<ClientIp>,
    ws: WebSocketUpgrade,
) -> Response {
    let now = state.clock.now();
    let held = admit(&state, ip, || state.limits.check_pair(ip, now));
    let seat = held.and_then(|held| Ok((held, state.pairs.allocate(now, life(&state))?)));
    match seat {
        Ok((held, seat)) => upgrade(ws, state, Ok(seat), held, None),
        Err(e) => ApiError::from(e).into_response(),
    }
}

async fn join(
    AxumState(state): AxumState<Arc<State>>,
    Extension(ClientIp(ip)): Extension<ClientIp>,
    Path(nameplate): Path<String>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let Ok(Route::Pair(nameplate)) = Route::parse(&format!("/v1/pair/{nameplate}")) else {
        return ApiError::from(Error::NotFound).into_response();
    };
    let now = state.clock.now();
    let invite = nameplate.len() != 3;
    let watcher = request_hash(&headers);
    // Every join to a code counts, a failed guess in its own table: one /64 tries the 1000 codes in no less
    // than 32 hours while wrong guesses never spend the allowance of allocations and real joins.
    // Invitation joins have their own hourly allowance beside that of the codes.
    let held = admit(&state, ip, || {
        if invite {
            state.limits.check_pair_invite(ip, now)
        } else if state.pairs.code_open(&nameplate, now) {
            state.limits.check_pair(ip, now)
        } else {
            state.limits.check_pair_failed(ip, now)
        }
    });
    let held = match held {
        Ok(h) => h,
        Err(e) => return ApiError::from(e).into_response(),
    };
    match state.pairs.join(&nameplate, invite, now, life(&state)) {
        Ok(seat) => {
            if seat.second {
                state.watches.finish_pair(&nameplate);
            }
            upgrade(ws, state, Ok(seat), held, watcher)
        }
        Err(Error::NameplateUsed) => upgrade(ws, state, Err(Error::NameplateUsed), held, watcher),
        Err(e) => ApiError::from(e).into_response(),
    }
}

fn closed(code: Error) -> PairRelayFrame {
    PairRelayFrame::Closed {
        code,
        ext: Ext::default(),
    }
}

async fn session(
    mut socket: WebSocket,
    state: Arc<State>,
    seat: Result<Seat, Error>,
    watcher: Option<Hash32>,
) {
    let wait = Duration::from_secs(state.config.timing.send_secs);
    match seat {
        Ok(seat) => {
            if let Some(ends) = run(&mut socket, &state, seat, wait, watcher).await {
                _ = send_ws(&mut socket, wait, frame(&closed(ends))).await;
            }
        }
        Err(code) => _ = send_ws(&mut socket, wait, frame(&closed(code))).await,
    }
    let close = CloseFrame {
        code: 1000,
        reason: "".into(),
    };
    _ = send_ws(&mut socket, wait, Message::Close(Some(close))).await;
    // A socket dropped with something unread is reset, and on Windows its peer then loses what it had not read.
    let read_out = async {
        for _ in 0..LEFT_MESSAGES {
            let Some(Ok(_)) = socket.recv().await else {
                return;
            };
        }
    };
    _ = tokio::time::timeout(LEFT, read_out).await;
}

fn frame(f: &PairRelayFrame) -> Message {
    Message::Binary(f.encode().into())
}

/// Sends a code's allocation to its first participant; `false` when the socket failed.
async fn announce(socket: &mut WebSocket, state: &State, seat: &Seat, wait: Duration) -> bool {
    if seat.second || seat.nameplate().len() != 3 {
        return true;
    }
    let allocated = PairRelayFrame::Allocated {
        nameplate: seat.nameplate().to_owned(),
        expires: state.clock.now() + life(state),
        ext: Ext::default(),
    };
    send_ws(socket, wait, frame(&allocated)).await.is_ok()
}

/// Bytes one participant may send through a channel; a real pairing moves at most about 49 MiB.
const SIDE_BYTES_MAX: u64 = 64 << 20;

/// Serves one participant until the channel ends; returns why (the code of the closing frame). A frame read from
/// the socket waits in `pending` until the peer's queue has room, and meanwhile the socket is not read but this
/// side's own inbox still is, so two sides that both send before reading never wait on each other.
async fn run(
    socket: &mut WebSocket,
    state: &Arc<State>,
    mut seat: Seat,
    wait: Duration,
    watcher: Option<Hash32>,
) -> Option<Error> {
    let span = Duration::from_secs(life(state));
    let mut deadline = Instant::now() + span;
    if !announce(socket, state, &seat, wait).await {
        return Some(Error::NotConnected);
    }
    let pair = !seat.second && seat.nameplate().len() == 22;
    let nameplate = seat.nameplate().to_owned();
    let mut next_try = pair_tick(state, &nameplate, pair, true, watcher.as_ref());
    let (mut pending, mut forwarded) = (None, 0u64);
    loop {
        let peer = seat.peer();
        tokio::select! {
            () = sleep_until(deadline) => {
                // Tell the peer why, before leaving makes it see a peer that is gone.
                if let Some(peer) = peer {
                    _ = peer.try_send(closed(Error::Expired));
                }
                return Some(Error::Expired);
            }
            () = sleep_until(next_try), if pair => {
                next_try = pair_tick(state, &nameplate, pair, false, watcher.as_ref());
            }
            inbox = seat.inbox.recv() => {
                let Some(f) = inbox else { return Some(Error::PeerGone) };
                if matches!(f, PairRelayFrame::PeerJoined(_)) && !seat.second {
                    deadline = Instant::now() + span;
                }
                if let Some(ends) = deliver(socket, f, wait).await {
                    return ends;
                }
            }
            permit = reserve(peer.clone()), if pending.is_some() => {
                // Without a peer (not there yet, or gone) the frame is dropped.
                if let (Some(permit), Some(f)) = (permit, pending.take()) {
                    permit.send(f);
                }
            }
            msg = socket.recv(), if pending.is_none() => match msg {
                None | Some(Err(_) | Ok(Message::Close(_))) => return Some(Error::PeerGone),
                Some(Ok(Message::Binary(b))) if (1..=65535).contains(&b.len()) => {
                    state.counters.add_control(b.len() as u64);
                    forwarded += b.len() as u64;
                    if forwarded > SIDE_BYTES_MAX {
                        return Some(Error::QuotaExceeded);
                    }
                    pending = Some(PairRelayFrame::Peer(b.to_vec()));
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                Some(Ok(_)) => return Some(Error::BadRequest),
            },
        }
    }
}

async fn reserve(peer: Option<Sender<PairRelayFrame>>) -> Option<OwnedPermit<PairRelayFrame>> {
    peer?.reserve_owned().await.ok()
}

/// Writes a frame of the inbox to the socket; `Some` when the session ends with it (and why).
async fn deliver(
    socket: &mut WebSocket,
    f: PairRelayFrame,
    wait: Duration,
) -> Option<Option<Error>> {
    let last = matches!(f, PairRelayFrame::Closed { .. });
    if send_ws(socket, wait, frame(&f)).await.is_err() {
        return Some(Some(Error::NotConnected));
    }
    last.then_some(None)
}
