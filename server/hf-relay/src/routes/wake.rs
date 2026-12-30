//! `POST /v1/wake/{mailbox}` (§8.8): forwards a wake to `hf-push`; nothing is checked against the mailbox,
//! which is offline by definition. The wake token is the authorisation and `hf-push` checks it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use axum::Router;
use axum::extract::{Request, State as AxumState};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use hf_proto::Error;
use hf_proto::common::{Hash32, Id16};
use hf_proto::limits::WATCH_REQUEST_MAX;
use hf_proto::push::{PushOutcome, PushRequest};
use hf_proto::relay::{Route, WakeRequest};

use super::{read_body, request_hash, request_target};
use crate::error::ApiError;
use crate::push::push;
use crate::state::State;

/// The `(mailbox, token hash)` pairs woken within the last `pipe_wait_secs`.
pub struct Woken {
    cap: usize,
    table: Mutex<HashMap<(Id16, Hash32), u64>>,
}

impl Woken {
    /// A table of at most `cap` entries.
    #[must_use]
    pub fn new(cap: usize) -> Woken {
        Woken {
            cap,
            table: Mutex::default(),
        }
    }

    fn table(&self) -> MutexGuard<'_, HashMap<(Id16, Hash32), u64>> {
        crate::lock(&self.table)
    }

    /// A full table forgets the entry closest to its end rather than this wake, which was sent.
    fn record(&self, mailbox: Id16, hash: Hash32, now: u64, life: u64) {
        let mut t = self.table();
        if t.len() >= self.cap {
            t.retain(|_, until| *until > now);
        }
        if t.len() >= self.cap
            && let Some(first) = t.iter().min_by_key(|(_, until)| **until).map(|(k, _)| *k)
        {
            t.remove(&first);
        }
        t.insert((mailbox, hash), now.saturating_add(life));
    }

    /// Whether a wake for this mailbox and token was reported sent within its window.
    #[must_use]
    pub fn recent(&self, mailbox: &Id16, hash: &Hash32, now: u64) -> bool {
        self.table()
            .get(&(*mailbox, *hash))
            .is_some_and(|until| *until > now)
    }

    /// Forgets the old entries.
    pub fn sweep(&self, now: u64) {
        self.table().retain(|_, until| *until > now);
    }
}

/// The route.
pub fn routes() -> Router<Arc<State>> {
    Router::new().route("/v1/wake/{mailbox}", post(wake))
}

async fn wake(AxumState(state): AxumState<Arc<State>>, req: Request) -> Response {
    wake_inner(&state, req)
        .await
        .unwrap_or_else(IntoResponse::into_response)
}

async fn wake_inner(state: &Arc<State>, req: Request) -> Result<Response, ApiError> {
    let Ok(Route::Wake(mailbox)) = Route::parse(&request_target(&req)) else {
        return Err(Error::NotFound.into());
    };
    let hash = request_hash(req.headers()).ok_or(Error::NotFound)?;
    let body = read_body(state, req, WATCH_REQUEST_MAX).await?;
    let wake = WakeRequest::decode(&body)?;
    let permit = state
        .push_permits
        .clone()
        .try_acquire_owned()
        .map_err(|_| Error::RateLimited)?;
    let request = PushRequest {
        token: wake.token,
        notice: wake.notice,
        mailbox: Some(mailbox),
        ..PushRequest::default()
    };
    let outcome = push(&state.config, &request).await;
    drop(permit);
    match outcome {
        Ok(PushOutcome::Sent) => {
            let life = state.config.limits.pipe_wait_secs;
            state.woken.record(mailbox, hash, state.clock.now(), life);
            Ok(StatusCode::ACCEPTED.into_response())
        }
        Ok(PushOutcome::Expired) => Err(Error::Expired.into()),
        Ok(PushOutcome::RateLimited) => Err(Error::RateLimited.into()),
        _ => Err(Error::PushFailed.into()),
    }
}
