//! `WS /v1/live` (§8.4): challenge, hello, welcome, then token updates until the connection ends.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::State as AxumState;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Extension, Router};
use hf_crypto::{ids, random, verify};
use hf_proto::Error;
use hf_proto::common::{Ext, Id16};
use hf_proto::limits::LIVE_MESSAGE_MAX;
use hf_proto::relay::{
    LIVE_SUBPROTOCOL, LiveChallenge, LiveHello, LiveToClient, LiveToRelay, LiveWelcome,
    is_unknown_live_frame,
};
use tokio::time::{Instant, interval_at, timeout};

use super::iroh::nodes::Nodes;
use super::{ClientIp, READ_BUFFER, register, send_ws, watch};
use crate::error::ApiError;
use crate::limits::ConnectionGuard;
use crate::places::{Place, Unproven};
use crate::state::State;

/// The route.
pub fn routes() -> Router<Arc<State>> {
    Router::new().route("/v1/live", get(upgrade))
}

async fn upgrade(
    AxumState(state): AxumState<Arc<State>>,
    Extension(ClientIp(ip)): Extension<ClientIp>,
    ws: WebSocketUpgrade,
) -> Response {
    let ws = ws.protocols([LIVE_SUBPROTOCOL]);
    if ws.selected_protocol().is_none() {
        return ApiError::from(Error::BadRequest).into_response();
    }
    // First its own limit: an address that is over it takes nobody's place.
    let guard = state.limits.open_connection(ip, state.clock.now());
    let held = guard.and_then(|guard| Ok((state.connections.take(Unproven::NoHello)?, guard)));
    let (place, guard) = match held {
        Ok(held) => held,
        Err(error) => return ApiError::from(error).into_response(),
    };
    let max = usize::try_from(LIVE_MESSAGE_MAX).unwrap_or(65536);
    ws.max_message_size(max)
        .max_frame_size(max)
        .max_write_buffer_size(4 * max)
        .read_buffer_size(READ_BUFFER)
        .on_upgrade(move |socket| session(socket, state, ip, place, guard))
}

/// Sends a frame; a device that does not take it within `timing.send_secs` loses its connection.
async fn send(
    socket: &mut WebSocket,
    state: &State,
    wait: Duration,
    frame: &LiveToClient,
) -> Result<(), Error> {
    let bytes = frame.encode();
    state.counters.add_control(bytes.len() as u64);
    send_ws(socket, wait, Message::Binary(bytes.into())).await
}

async fn session(
    mut socket: WebSocket,
    state: Arc<State>,
    ip: std::net::IpAddr,
    mut place: Place,
    _guard: ConnectionGuard,
) {
    let wait = Duration::from_secs(state.config.timing.send_secs);
    let greeted = tokio::select! {
        // Another has the place: gone at once, with no goodbye that it might not read.
        () = place.lost() => return,
        greeted = async {
            let result = match greet(&mut socket, &state, ip, wait).await {
                Ok(Some(greeted)) => return Some(greeted),
                Ok(None) => Ok(()),
                Err(code) => Err(code),
            };
            farewell(&mut socket, &state, wait, result).await;
            None
        } => greeted,
    };
    let Some((id, hello)) = greeted else {
        return;
    };
    if place.keep().is_ok() {
        let result = run(&mut socket, &state, id, &hello, wait).await;
        farewell(&mut socket, &state, wait, result).await;
    }
}

/// Says why the connection ends, if it is for an error, and closes it.
async fn farewell(
    socket: &mut WebSocket,
    state: &State,
    wait: Duration,
    result: Result<(), Error>,
) {
    if let Err(code) = result {
        let error = ApiError::from(code).body();
        _ = send(socket, state, wait, &LiveToClient::Error(error)).await;
    }
    let close = CloseFrame {
        code: 1000,
        reason: "".into(),
    };
    _ = send_ws(socket, wait, Message::Close(Some(close))).await;
}

/// Reads the next frame of the device; `None` when the connection ended.
async fn receive(socket: &mut WebSocket, state: &State) -> Result<Option<LiveToRelay>, Error> {
    loop {
        match socket.recv().await {
            None | Some(Err(_) | Ok(Message::Close(_))) => return Ok(None),
            Some(Ok(Message::Binary(b))) => {
                state.counters.add_control(b.len() as u64);
                return LiveToRelay::decode(&b).map(Some);
            }
            Some(Ok(Message::Text(_))) => return Err(Error::BadRequest),
            Some(Ok(_)) => {}
        }
    }
}

/// The challenge, and a `hello` that is accepted; `None` when the device left before.
async fn greet(
    socket: &mut WebSocket,
    state: &Arc<State>,
    ip: std::net::IpAddr,
    wait: Duration,
) -> Result<Option<(Id16, Box<LiveHello>)>, Error> {
    let nonce = random::bytes::<32>().map_err(|_| Error::Internal)?;
    let challenge = LiveChallenge {
        nonce,
        time: state.clock.now(),
        registration: register::new_challenge(state)?,
        ext: Ext::default(),
    };
    send(socket, state, wait, &LiveToClient::Challenge(challenge)).await?;
    let wait = Duration::from_secs(state.config.timing.hello_secs);
    let hello = match timeout(wait, receive(socket, state)).await {
        Ok(Ok(Some(LiveToRelay::Hello(h)))) => h,
        Ok(Ok(None)) => return Ok(None),
        Ok(Err(e)) => return Err(e),
        _ => return Err(Error::BadRequest),
    };
    let id = admit(state, ip, &hello, &nonce).await?;
    Ok(Some((id, hello)))
}

async fn run(
    socket: &mut WebSocket,
    state: &Arc<State>,
    id: Id16,
    hello: &LiveHello,
    wait: Duration,
) -> Result<(), Error> {
    let hashes = hello.token_hashes.as_deref().unwrap_or_default();
    let attached = state.attach(&id, hashes)?;
    // Its signature by the node key was checked in `admit`.
    let _node = Nodes::enter(state, hello.node_id, id);
    watch::fire(state, &id, hashes);
    let now = state.clock.now();
    let welcome = LiveWelcome {
        quota: state.quota.live_status(&id, now),
        ext: Ext::default(),
    };
    let result = match send(
        socket,
        state,
        wait,
        &LiveToClient::Welcome(Box::new(welcome)),
    )
    .await
    {
        Ok(()) => {
            let conn = Conn {
                id,
                number: attached.id,
                wait,
            };
            // What was sent while the device was not here: after a wake, or with a `GET` in mind.
            match offer_waiting(socket, state, &conn).await {
                Ok(()) => serve(socket, state, &conn, attached.replaced, attached.frames).await,
                Err(e) => Err(e),
            }
        }
        Err(e) => Err(e),
    };
    _ = state.detach(&id, attached.id);
    result
}

/// The checks between `hello` and `welcome`: signatures and registration (public for the fuzz target).
///
/// # Errors
/// `AuthFailed` for a bad signature, and what [`register::registration`] refuses.
pub async fn admit(
    state: &Arc<State>,
    ip: std::net::IpAddr,
    hello: &LiveHello,
    nonce: &[u8; 32],
) -> Result<Id16, Error> {
    verify::live_hello(hello, nonce, &state.config.origin)?;
    register::registration(state, ip, hello).await?;
    Ok(ids::mailbox_id(&hello.mailbox_key))
}

/// What a live connection is: its mailbox and what it proved.
struct Conn {
    id: Id16,
    /// Which of the mailbox's connections this is.
    number: u64,
    wait: Duration,
}

async fn serve(
    socket: &mut WebSocket,
    state: &Arc<State>,
    conn: &Conn,
    mut replaced: tokio::sync::oneshot::Receiver<()>,
    mut frames: tokio::sync::mpsc::Receiver<LiveToClient>,
) -> Result<(), Error> {
    let timing = &state.config.timing;
    let period = Duration::from_secs(timing.ping_secs.max(1));
    let idle = Duration::from_secs(timing.idle_secs);
    let mut ping = interval_at(Instant::now() + period, period);
    let mut last_heard = Instant::now();
    loop {
        tokio::select! {
            _ = &mut replaced => return Ok(()),
            Some(frame) = frames.recv() => send(socket, state, conn.wait, &frame).await?,
            _ = ping.tick() => {
                if last_heard.elapsed() > idle {
                    return Ok(());
                }
                send_ws(socket, conn.wait, Message::Ping(Vec::new().into())).await?;
            }
            frame = socket.recv() => {
                last_heard = Instant::now();
                match frame {
                    None | Some(Err(_) | Ok(Message::Close(_))) => return Ok(()),
                    Some(Ok(Message::Binary(b))) => {
                        state.counters.add_control(b.len() as u64);
                        on_frame(socket, state, conn, &b).await?;
                    }
                    Some(Ok(Message::Text(_))) => return Err(Error::BadRequest),
                    // Pings and pongs count against the frame limit too.
                    Some(Ok(_)) => state.limits.check_mailbox(conn.id)?,
                }
            }
        }
    }
}

/// One binary message after `hello`. A bad frame ends the connection.
async fn on_frame(
    socket: &mut WebSocket,
    state: &Arc<State>,
    conn: &Conn,
    bytes: &[u8],
) -> Result<(), Error> {
    // Counted before decoding, so a frame the decoder refuses or ignores counts too.
    state.limits.check_mailbox(conn.id)?;
    let frame = match LiveToRelay::decode(bytes) {
        // A device of before sends type 9, now reserved, and a later one may send others.
        Err(_) if is_unknown_live_frame(bytes) => return Ok(()),
        frame => frame?,
    };
    match frame {
        LiveToRelay::Tokens(update) => {
            state.update_tokens(&conn.id, &update)?;
            watch::fire(state, &conn.id, &update.add);
            offer_waiting(socket, state, conn).await?;
        }
        LiveToRelay::QueryReply(reply) => state.queries.resolve(conn.id, reply.id, reply.head),
        LiveToRelay::Hello(_) => return Err(Error::BadRequest),
    }
    Ok(())
}

/// Sends the offers of the `PUT`s waiting for this mailbox with a token it registered, each once.
async fn offer_waiting(socket: &mut WebSocket, state: &State, conn: &Conn) -> Result<(), Error> {
    let registered = |token: &_| state.token_live(&conn.id, token);
    for offer in state.hub.unoffered(&conn.id, conn.number, registered) {
        send(socket, state, conn.wait, &LiveToClient::PipeOffer(offer)).await?;
    }
    Ok(())
}
