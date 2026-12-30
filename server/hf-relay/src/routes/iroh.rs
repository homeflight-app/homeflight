//! `iroh-relay`'s own protocol, served here with its library so that what it carries spends the same daily
//! limit as the pipe (§10 rule 1): `iroh-relay` itself does not count by device. It serves only those whose
//! node id was proven in a `hello` (§8.4 rule 2).

pub mod nodes;

use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll, ready};
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Extension, State as AxumState};
use axum::http::{Request, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use futures_util::{Sink, Stream};
use hf_proto::Error;
use iroh_relay::http::ProtocolVersion;
use iroh_relay::protos::streams::StreamError;
use iroh_relay::protos::{handshake, relay::MAX_PACKET_SIZE};
use iroh_relay::server::client::Config;
use iroh_relay::server::clients::Clients;
use iroh_relay::server::streams::{Bucket, RelayedStream};
use iroh_relay::server::{Access, AllowAll, ClientRequest, DynAccessControl, Metrics, RelayUrls};
use iroh_relay::{ExportKeyingMaterial, KeyCache};
use tokio::time::{Sleep, sleep_until, timeout};

use self::nodes::{Nodes, Relayed};
use super::{ClientIp, READ_BUFFER};
use crate::error::ApiError;
use crate::limits::ConnectionGuard;
use crate::places::{Place, Unproven};
use crate::quota::Payer;
use crate::state::State;

/// How long a device has to prove its node id and be known; its iroh gives up after as much.
const GREETING: Duration = Duration::from_secs(10);
/// Frames that wait for one device: 64 KiB each at most, about 12 KiB in a transfer.
const QUEUE: usize = 128;
/// Bytes that wait for all the devices together. What does not fit is lost and iroh sends it again, slower.
const QUEUED_MAX: usize = 64 * 1024 * 1024;
/// How often the speed limit gives more bytes.
const REFILL: Duration = Duration::from_millis(100);

/// What the devices connected with this protocol share.
pub struct Iroh {
    urls: RelayUrls,
    clients: Clients,
    metrics: Arc<Metrics>,
    queued: Arc<AtomicUsize>,
}

impl Iroh {
    /// The relay announced as `url`, which each device signs to connect; `None` when none is announced or it is
    /// not a URL.
    #[must_use]
    pub fn new(url: Option<&str>) -> Option<Iroh> {
        Some(Iroh {
            urls: RelayUrls::new([url?.parse().ok()?]).ok()?,
            clients: Clients::default(),
            metrics: Arc::default(),
            queued: Arc::default(),
        })
    }
}

/// The routes of an `iroh-relay`: `/ping` and `/generate_204` say that it is there.
pub fn routes() -> Router<Arc<State>> {
    let ping = || async { [(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")] };
    Router::new()
        .route("/relay", get(upgrade))
        .route("/ping", get(ping))
        .route("/generate_204", get(|| async { StatusCode::NO_CONTENT }))
}

async fn upgrade(
    AxumState(state): AxumState<Arc<State>>,
    Extension(ClientIp(ip)): Extension<ClientIp>,
    ws: WebSocketUpgrade,
) -> Response {
    // Only the version that signs the URL: a proof for another relay is of no use here.
    let ws = ws.protocols([ProtocolVersion::V3.to_str()]);
    if state.iroh.is_none() || ws.selected_protocol().is_none() {
        return ApiError::from(Error::BadRequest).into_response();
    }
    let guard = state.limits.open_connection(ip, state.clock.now());
    let held = guard.and_then(|guard| Ok((state.connections.take(Unproven::NoHello)?, guard)));
    let (mut place, guard) = match held {
        Ok(held) => held,
        Err(error) => return ApiError::from(error).into_response(),
    };
    ws.max_message_size(2 * MAX_PACKET_SIZE)
        .read_buffer_size(READ_BUFFER)
        .on_upgrade(move |ws| async move {
            let mut socket = Socket { ws, known: None };
            let greeted = tokio::select! {
                () = place.lost() => return,
                greeted = timeout(GREETING, greet(&mut socket, &state, ip)) => greeted,
            };
            let Ok(Some((admitted, relayed))) = greeted else {
                return;
            };
            if place.keep().is_ok() {
                let cap = i64::try_from(state.config.limits.pipe_bytes_per_second).unwrap_or(0);
                socket.known = Some(Known {
                    state: state.clone(),
                    speed: Bucket::new(cap / 10, cap, REFILL).ok(),
                    rest: None,
                    held: (relayed, place, guard),
                });
                run(socket, admitted, &state);
            }
        })
}

/// The proof of the node id, and whether it is known.
async fn greet(
    socket: &mut Socket,
    state: &Arc<State>,
    ip: std::net::IpAddr,
) -> Option<(iroh_relay::server::OnDisconnectGuard, Relayed)> {
    let urls = &state.iroh.as_ref()?.urls;
    let proven = handshake::serverside_url_bound(socket, None, urls)
        .await
        .ok()?;
    let id = *proven.client_key.as_bytes();
    let Some(relayed) = Nodes::relay(state, id, ip).await else {
        _ = proven
            .authorize_if(Access::Deny { reason: None }, socket)
            .await;
        return None;
    };
    let (request, ()) = Request::new(()).into_parts();
    let request = ClientRequest::new(proven.client_key, ProtocolVersion::V3, request);
    let all: Arc<dyn DynAccessControl> = Arc::new(AllowAll);
    let admitted = proven.authorize_with(&request, &all, socket).await.ok()?;
    Some((admitted, relayed))
}

/// Hands the connection to `iroh-relay`, in a task of its own.
fn run(socket: Socket, admitted: iroh_relay::server::OnDisconnectGuard, state: &State) {
    let Some(iroh) = &state.iroh else { return };
    // No cache of keys: it would remember who was here.
    let stream = RelayedStream::new(socket, KeyCache::new(0));
    let mut config = Config::new(admitted, stream, ProtocolVersion::V3);
    config.channel_capacity = QUEUE;
    iroh.clients.register(config, iroh.metrics.clone());
}

/// What a connection holds once its node id is known; dropped with it.
struct Known {
    state: Arc<State>,
    speed: Option<Bucket>,
    /// Until when nothing is read, over the speed limit.
    rest: Option<Pin<Box<Sleep>>>,
    held: (Relayed, Place, ConnectionGuard),
}

impl Known {
    /// `frame`, charged to the device it is for as an object of the pipe is, and to what this one may send;
    /// `None` when it goes no further.
    fn pass(&mut self, frame: Bytes) -> Option<Bytes> {
        if let Some(Err(until)) = self.speed.as_mut().map(|s| s.consume(frame.len())) {
            self.rest = Some(Box::pin(sleep_until(until)));
        }
        // Types 4 and 5 carry datagrams: the node id they are for comes next.
        let (4 | 5, Some(to)) = (*frame.first()?, frame.get(1..33)) else {
            return Some(frame);
        };
        let (state, len) = (&self.state, frame.len());
        let (mailbox, ip) = state.nodes.receiver(to.try_into().ok()?)?;
        let (sender, _) = state.nodes.receiver(&self.held.0.1)?;
        let queued = &state.iroh.as_ref()?.queued;
        if queued.load(Ordering::Relaxed) > QUEUED_MAX {
            return None;
        }
        let now = state.clock.now();
        let tag = state.limits.ip_tag(ip, now).ok()?;
        let payer = Payer::free(mailbox).with_ip(ip, tag).with_sender(sender);
        if !state.quota.carry(&payer, len as u64, now) {
            return None;
        }
        state.counters.add_pipe(len as u64);
        queued.fetch_add(len, Ordering::Relaxed);
        Some(Bytes::from_owner(Queued(frame, queued.clone())))
    }
}

/// A frame that counts as waiting until its last copy is written or lost.
struct Queued(Bytes, Arc<AtomicUsize>);

impl AsRef<[u8]> for Queued {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl Drop for Queued {
    fn drop(&mut self) {
        self.1.fetch_sub(self.0.len(), Ordering::Relaxed);
    }
}

/// The WebSocket as `iroh-relay` wants it: one binary message is one frame.
struct Socket {
    ws: WebSocket,
    known: Option<Known>,
}

impl Stream for Socket {
    type Item = Result<Bytes, StreamError>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let Socket { ws, known } = &mut *self;
        loop {
            if let Some(known) = known
                && let Some(rest) = &mut known.rest
            {
                ready!(rest.as_mut().poll(cx));
                known.rest = None;
            }
            let frame = match ready!(Pin::new(&mut *ws).poll_next(cx)) {
                Some(Ok(Message::Binary(frame))) => frame,
                None | Some(Ok(Message::Close(_))) => return Poll::Ready(None),
                Some(Ok(_)) => continue,
                Some(Err(e)) => return Poll::Ready(Some(Err(StreamError::from_std(e)))),
            };
            let frame = match known {
                Some(known) => known.pass(frame),
                None => Some(frame),
            };
            if let Some(frame) = frame {
                return Poll::Ready(Some(Ok(frame)));
            }
        }
    }
}

impl Sink<Bytes> for Socket {
    type Error = StreamError;

    fn poll_ready(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), StreamError>> {
        Pin::new(&mut self.ws)
            .poll_ready(cx)
            .map_err(StreamError::from_std)
    }

    fn start_send(mut self: Pin<&mut Self>, frame: Bytes) -> Result<(), StreamError> {
        let ws = Pin::new(&mut self.ws);
        ws.start_send(Message::Binary(frame))
            .map_err(StreamError::from_std)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), StreamError>> {
        Pin::new(&mut self.ws)
            .poll_flush(cx)
            .map_err(StreamError::from_std)
    }

    fn poll_close(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), StreamError>> {
        Pin::new(&mut self.ws)
            .poll_close(cx)
            .map_err(StreamError::from_std)
    }
}

/// Caddy ends TLS, so there is no key of the session to sign: the device signs a challenge.
impl ExportKeyingMaterial for Socket {
    fn export_keying_material<T: AsMut<[u8]>>(
        &self,
        _: T,
        _: &[u8],
        _: Option<&[u8]>,
    ) -> Option<T> {
        None
    }
}
