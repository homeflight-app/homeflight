//! The routes. Later cards add a module and one line to [`router`].

pub mod capabilities;
pub mod iroh;
pub mod live;
pub mod mailbox;
pub mod owner;
pub mod pair;
pub mod pipe;
pub mod presence;
pub mod query;
pub mod register;
pub mod wake;
pub mod watch;

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;

use axum::Router;
use axum::extract::{ConnectInfo, Request, State as AxumState};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};

use crate::error::ApiError;
use crate::state::State;

/// What each WebSocket allocates to read into as soon as it opens; a longer frame makes it grow. The default
/// is 128 KiB, for connections that hold for a minute without any proof.
const READ_BUFFER: usize = 8 * 1024;

/// The IP of the client, as the limits see it. Set on every request by [`ip_limit`].
#[derive(Clone, Copy, Debug)]
pub struct ClientIp(pub IpAddr);

/// All the routes, behind the per-IP limit (§8.15 rule 1: `429` before any body is read).
pub fn router(state: Arc<State>) -> Router {
    let modules = [
        capabilities::routes(),
        iroh::routes(),
        live::routes(),
        pipe::routes(),
        presence::routes(),
        watch::routes(),
        wake::routes(),
        query::routes(),
        mailbox::routes(state.config.mailbox.enabled),
        pair::routes(),
    ];
    modules
        .into_iter()
        .fold(Router::new(), Router::merge)
        .layer(middleware::from_fn_with_state(state.clone(), ip_limit))
        .with_state(state)
}

/// The request target as sent: path and query.
pub(crate) fn request_target(req: &Request) -> String {
    req.uri()
        .path_and_query()
        .map_or_else(|| req.uri().path().to_owned(), |p| p.as_str().to_owned())
}

/// The hash of the `HF-Token` of a request, `None` when it is missing or malformed.
pub(crate) fn request_hash(headers: &axum::http::HeaderMap) -> Option<hf_proto::common::Hash32> {
    let value = headers.get("hf-token")?.to_str().ok()?;
    let token = hf_proto::relay::parse_hash_header(value).ok()?;
    Some(hf_crypto::ids::token_hash(&token))
}

/// The body of a request of at most `max` bytes, judged by its `Content-Length` before any byte is read, and
/// read within `timing.send_secs`: a body that never arrives must not hold a socket.
pub(crate) async fn read_body(
    state: &State,
    req: Request,
    max: u64,
) -> Result<axum::body::Bytes, ApiError> {
    let declared = req
        .headers()
        .get(axum::http::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    if declared.is_none_or(|n| n > max) {
        return Err(declared
            .map_or(hf_proto::Error::BadRequest, |_| hf_proto::Error::TooLarge)
            .into());
    }
    let limit = usize::try_from(max).unwrap_or(usize::MAX);
    let wait = std::time::Duration::from_secs(state.config.timing.send_secs);
    match tokio::time::timeout(wait, axum::body::to_bytes(req.into_body(), limit)).await {
        Ok(Ok(body)) => Ok(body),
        _ => Err(hf_proto::Error::BadRequest.into()),
    }
}

/// Writes `message` to a WebSocket within `wait`; a peer that does not take it is as good as gone.
pub(crate) async fn send_ws(
    socket: &mut axum::extract::ws::WebSocket,
    wait: std::time::Duration,
    message: axum::extract::ws::Message,
) -> Result<(), hf_proto::Error> {
    match tokio::time::timeout(wait, socket.send(message)).await {
        Ok(Ok(())) => Ok(()),
        _ => Err(hf_proto::Error::NotConnected),
    }
}

fn client_ip(state: &State, req: &Request) -> IpAddr {
    let peer = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED), |c| c.0.ip());
    if !state
        .config
        .trusted_proxies
        .iter()
        .any(|n| n.contains(peer))
    {
        return peer;
    }
    req.headers()
        .get_all("x-forwarded-for")
        .iter()
        .next_back()
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.rsplit(',').next())
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(peer)
}

async fn ip_limit(
    AxumState(state): AxumState<Arc<State>>,
    mut req: Request,
    next: Next,
) -> Response {
    let ip = client_ip(&state, &req);
    if let Err(code) = state.limits.check_ip(ip, state.clock.now()) {
        let mut e = ApiError::from(code);
        e.retry_after = Some(1);
        return e.into_response();
    }
    req.extensions_mut().insert(ClientIp(ip));
    next.run(req).await
}
