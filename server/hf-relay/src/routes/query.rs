//! `GET /v1/wake-token/{mailbox}` and `GET /v1/card/{mailbox}` (§8.9): the relay asks the live device and
//! hands the sender whatever kind-2 head comes back. It cannot read the head.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State as AxumState};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use hf_proto::Error;
use hf_proto::common::{Hash32, Id16};
use hf_proto::relay::{LiveToClient, QueryKind, RelayQuery, Route};
use tokio::sync::oneshot;
use tokio::time::timeout;

use super::{ClientIp, request_hash, request_target};
use crate::error::ApiError;
use crate::state::State;

/// Queries waiting for one mailbox, for one token hash, for one IP prefix, and for all.
const PER_MAILBOX: usize = 4;
const PER_TOKEN: usize = 2;
const PER_PREFIX: usize = 32;
const TOTAL: usize = 16384;

type Reply = oneshot::Receiver<Option<Vec<u8>>>;

struct Waiter {
    answer: oneshot::Sender<Option<Vec<u8>>>,
    hash: Hash32,
    prefix: [u8; 16],
}

/// Queries sent to a device and not answered yet.
#[derive(Default)]
pub struct Queries {
    waiting: Mutex<HashMap<(Id16, u64), Waiter>>,
}

/// A query waiting for its reply; dropping it forgets the query on every path, including a requester that hung
/// up and dropped the handler.
pub struct Pending<'a> {
    queries: &'a Queries,
    key: (Id16, u64),
    /// The device's reply.
    pub reply: Reply,
}

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        self.queries.waiting().remove(&self.key);
    }
}

impl Queries {
    fn waiting(&self) -> MutexGuard<'_, HashMap<(Id16, u64), Waiter>> {
        crate::lock(&self.waiting)
    }

    fn begin(&self, mailbox: Id16, hash: Hash32, prefix: [u8; 16]) -> Result<Pending<'_>, Error> {
        // A random id tells a device nothing about other queries.
        let id = u64::from_be_bytes(hf_crypto::random::bytes().map_err(|_| Error::Internal)?);
        let mut w = self.waiting();
        let (mut mine, mut token, mut from) = (0, 0, 0);
        for ((m, _), q) in w.iter() {
            mine += usize::from(*m == mailbox);
            token += usize::from(*m == mailbox && q.hash == hash);
            from += usize::from(q.prefix == prefix);
        }
        let full = mine >= PER_MAILBOX || token >= PER_TOKEN || from >= PER_PREFIX;
        if full || w.len() >= TOTAL || w.contains_key(&(mailbox, id)) {
            return Err(Error::RateLimited);
        }
        let (answer, reply) = oneshot::channel();
        let waiter = Waiter {
            answer,
            hash,
            prefix,
        };
        w.insert((mailbox, id), waiter);
        Ok(Pending {
            queries: self,
            key: (mailbox, id),
            reply,
        })
    }

    /// The `query-reply` of `mailbox` to query `id`; ignored when no such query waits (a device cannot
    /// answer another mailbox's query).
    pub fn resolve(&self, mailbox: Id16, id: u64, head: Option<Vec<u8>>) {
        if let Some(q) = self.waiting().remove(&(mailbox, id)) {
            _ = q.answer.send(head);
        }
    }

    /// Queries waiting.
    #[must_use]
    pub fn len(&self) -> usize {
        self.waiting().len()
    }

    /// Whether none wait.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// The routes.
pub fn routes() -> Router<Arc<State>> {
    Router::new()
        .route("/v1/wake-token/{mailbox}", get(query))
        .route("/v1/card/{mailbox}", get(query))
}

async fn query(AxumState(state): AxumState<Arc<State>>, req: Request) -> Response {
    let asked = parse(&state, &req);
    match asked {
        Ok(asked) => ask(&state, asked)
            .await
            .unwrap_or_else(IntoResponse::into_response),
        Err(e) => e.into_response(),
    }
}

type Asked = (Id16, Id16, QueryKind, Hash32, [u8; 16]);

fn parse(state: &State, req: &Request) -> Result<Asked, ApiError> {
    let (mailbox, device, kind) = match Route::parse(&request_target(req)) {
        Ok(Route::WakeTokenQuery(m, d)) => (m, d, QueryKind::WakeToken),
        Ok(Route::CardQuery(m, d)) => (m, d, QueryKind::Card),
        _ => return Err(Error::NotFound.into()),
    };
    let hash = request_hash(req.headers()).ok_or(Error::NotFound)?;
    if !state.token_live(&mailbox, &hash) {
        return Err(Error::NotFound.into());
    }
    let ip = req.extensions().get::<ClientIp>().ok_or(Error::Internal)?.0;
    let prefix = state.limits.ip_tag(ip, state.clock.now())?;
    Ok((mailbox, device, kind, hash, prefix))
}

async fn ask(
    state: &Arc<State>,
    (mailbox, device, kind, hash, prefix): Asked,
) -> Result<Response, ApiError> {
    let mut pending = state.queries.begin(mailbox, hash, prefix)?;
    let frame = LiveToClient::Query(RelayQuery {
        id: pending.key.1,
        kind,
        token_hash: hash,
        device,
        ..RelayQuery::default()
    });
    if !state.push_frame(&mailbox, frame) {
        return Err(Error::NotFound.into());
    }
    let wait = Duration::from_secs(state.config.timing.query_secs);
    let head = timeout(wait, &mut pending.reply).await;
    drop(pending);
    match head {
        Ok(Ok(Some(head))) => Ok((
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/octet-stream")],
            Body::from(head),
        )
            .into_response()),
        _ => Err(Error::NotFound.into()),
    }
}
