//! Opening a live connection (§8.4): challenge, registration (proof of work), hello, welcome.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use hf_crypto::keys::Signer;
use hf_crypto::{ids, pow};
use hf_proto::limits::{LIVE_MESSAGE_MAX, TOKEN_HASHES_PER_MESSAGE};
use hf_proto::relay::{
    LIVE_SUBPROTOCOL, LiveChallenge, LiveHello, LiveToClient, LiveToRelay, LiveWelcome,
    Registration, TokenUpdate, is_unknown_live_frame,
};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{self, Message};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use crate::core::{ConnectionState, Core, lock};
use crate::dial::websocket;
use crate::error::ClientError;
use crate::http::map_error;

pub(crate) type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Longest wait for each step of the handshake.
const STEP: Duration = Duration::from_secs(15);
/// Longest wait for a frame to leave.
const SEND: Duration = Duration::from_secs(30);
/// Proof-of-work searches stop this long after the challenge, before it expires (§8.5 rule 1).
const POW_BUDGET: Duration = Duration::from_mins(4);

/// Token hashes in one frame.
pub(crate) fn hashes_per_frame() -> usize {
    usize::try_from(TOKEN_HASHES_PER_MESSAGE).unwrap_or(1024)
}

/// A binary message of the relay; `None` for a frame of a type this version does not know, which a later
/// relay may send.
pub(crate) fn decode(message: &[u8]) -> Result<Option<LiveToClient>, ClientError> {
    match LiveToClient::decode(message) {
        Ok(frame) => Ok(Some(frame)),
        Err(_) if is_unknown_live_frame(message) => Ok(None),
        Err(_) => Err(ClientError::Protocol),
    }
}

/// The next frame from the relay. Anything that is not a binary message with a frame is an error.
pub(crate) async fn next_frame(ws: &mut Ws) -> Result<LiveToClient, ClientError> {
    loop {
        match ws.next().await {
            Some(Ok(Message::Binary(b))) => {
                if let Some(frame) = decode(&b)? {
                    return Ok(frame);
                }
            }
            Some(Ok(Message::Text(_))) => return Err(ClientError::Protocol),
            Some(Ok(Message::Close(_)) | Err(_)) | None => return Err(ClientError::Transport),
            Some(Ok(_)) => {}
        }
    }
}

pub(crate) async fn send_frame(ws: &mut Ws, frame: &LiveToRelay) -> Result<(), ClientError> {
    send_frame_within(ws, frame, SEND).await
}

/// Sends one frame, giving up after `limit`.
pub(crate) async fn send_frame_within(
    ws: &mut Ws,
    frame: &LiveToRelay,
    limit: Duration,
) -> Result<(), ClientError> {
    timeout(limit, ws.send(Message::Binary(frame.encode().into())))
        .await
        .map_err(|_| ClientError::Transport)?
        .map_err(|_| ClientError::Transport)
}

async fn connect(core: &Core) -> Result<Ws, ClientError> {
    let mut req = core
        .ws_url()
        .into_client_request()
        .map_err(|_| ClientError::Protocol)?;
    req.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        LIVE_SUBPROTOCOL
            .parse()
            .map_err(|_| ClientError::Protocol)?,
    );
    let max = usize::try_from(LIVE_MESSAGE_MAX).unwrap_or(65536);
    let config = WebSocketConfig::default()
        .max_message_size(Some(max))
        .max_frame_size(Some(max));
    timeout(STEP, websocket(req, config, core.tls.clone()))
        .await
        .map_err(|_| ClientError::Transport)?
        .map_err(|error| match error {
            tungstenite::Error::Http(no) => {
                let body = no.body().as_deref().unwrap_or_default();
                map_error(no.status().as_u16(), no.headers(), body).0
            }
            _ => ClientError::Transport,
        })
}

/// A proof of work for the challenge.
async fn registration(
    core: &Arc<Core>,
    challenge: &LiveChallenge,
    stop: &Arc<AtomicBool>,
) -> Result<Registration, ClientError> {
    let said = timeout(STEP, core.capabilities());
    let said = said.await.map_err(|_| ClientError::Transport)??;
    *lock(&core.iroh_relay) = said.iroh_relay;
    let params = said.pow;
    let mailbox = core.keys.mailbox.public();
    let (salt, stop) = (challenge.registration.clone(), stop.clone());
    let start = Instant::now();
    *lock(&core.step) = None;
    let solved = tokio::task::spawn_blocking(move || {
        pow::solve(&params, &mailbox, &salt, |_| {
            !stop.load(Ordering::Relaxed) && start.elapsed() < POW_BUDGET
        })
    })
    .await
    .map_err(|_| ClientError::Protocol)?;
    match solved {
        Ok(Some(s)) => Ok(Registration::Pow(s)),
        Ok(None) => Err(ClientError::Closed),
        // Parameters above the caps, or a challenge that is no salt: the relay is unavailable.
        Err(_) => Err(ClientError::Protocol),
    }
}

fn hello(
    core: &Core,
    challenge: &LiveChallenge,
    registration: Registration,
    hashes: &[[u8; 32]],
) -> LiveHello {
    let (mailbox, node) = (core.keys.mailbox.public(), core.keys.node.public());
    let origin = &core.config.origin;
    LiveHello {
        mailbox_key: mailbox,
        sig: core
            .keys
            .mailbox
            .sign_live_hello(&challenge.nonce, origin, &node),
        node_id: node,
        registration: Some(registration),
        token_hashes: Some(hashes.to_vec()),
        node_sig: core
            .keys
            .node
            .sign_live_hello_proof(&challenge.nonce, origin, &mailbox),
        ..LiveHello::default()
    }
}

/// An open connection: the socket and its welcome.
pub(crate) struct Opened {
    pub ws: Ws,
    pub welcome: LiveWelcome,
}

/// A step of a try begins.
pub(crate) fn step(core: &Core) {
    *lock(&core.step) = Some(tokio::time::Instant::now());
}

/// Connects, registers and registers the token hashes held; returns after the `welcome`.
pub(crate) async fn open(core: &Arc<Core>, stop: &Arc<AtomicBool>) -> Result<Opened, ClientError> {
    let mut ws = connect(core).await?;
    step(core);
    let challenge = match timeout(STEP, next_frame(&mut ws)).await {
        Ok(Ok(LiveToClient::Challenge(c))) => c,
        Ok(Err(e)) => return Err(e),
        _ => return Err(ClientError::Protocol),
    };
    core.learn_time(challenge.time);
    step(core);
    let reg = registration(core, &challenge, stop).await?;
    let held: Vec<[u8; 32]> = lock(&core.tokens).iter().copied().collect();
    let first = held.len().min(hashes_per_frame());
    let frame = hello(core, &challenge, reg, &held[..first]);
    send_frame(&mut ws, &LiveToRelay::Hello(Box::new(frame))).await?;
    let welcome = loop {
        match timeout(STEP, next_frame(&mut ws)).await {
            Ok(Ok(LiveToClient::Welcome(w))) => break *w,
            Ok(Ok(LiveToClient::Error(e))) => return Err(e.code.into()),
            Ok(Ok(_)) => {}
            Ok(Err(e)) => return Err(e),
            Err(_) => return Err(ClientError::Transport),
        }
    };
    *lock(&core.quota) = Some(welcome.quota.clone());
    for chunk in held[first..].chunks(hashes_per_frame()) {
        let update = TokenUpdate {
            add: chunk.to_vec(),
            ..TokenUpdate::default()
        };
        send_frame(&mut ws, &LiveToRelay::Tokens(update)).await?;
    }
    core.connection.send_replace(ConnectionState::Up);
    Ok(Opened { ws, welcome })
}

/// The hash of a send token as a receiver registers it (§8.2 rule 2).
#[must_use]
pub fn token_hash(send_token: &[u8; 16]) -> [u8; 32] {
    ids::token_hash(&ids::relay_token(send_token))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::future::pending;

    use tokio::net::TcpListener;

    use super::*;

    #[tokio::test]
    async fn send_to_a_peer_that_does_not_read_times_out() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let _ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            pending::<()>().await;
        });
        let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}"))
            .await
            .unwrap();
        let frame = LiveToRelay::Tokens(TokenUpdate {
            add: vec![[0; 32]; 1024],
            ..TokenUpdate::default()
        });
        let whole = async {
            for _ in 0..5000 {
                if matches!(
                    send_frame_within(&mut ws, &frame, Duration::from_millis(200)).await,
                    Err(ClientError::Transport)
                ) {
                    return true;
                }
            }
            false
        };
        assert!(
            timeout(Duration::from_secs(30), whole).await.unwrap(),
            "no transport error in 5000 sends"
        );
    }
}
