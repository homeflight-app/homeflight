//! `POST /v1/watch/{mailbox}` (§8.7): a watcher asks to be woken when the mailbox comes back. The watch
//! lives in RAM; when the mailbox registers its token hash the relay sends the watcher's wake token to
//! `hf-push`.

use std::sync::Arc;

use axum::Router;
use axum::extract::{Request, State as AxumState};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use hf_proto::Error;
use hf_proto::common::{Hash32, Id16};
use hf_proto::limits::{SELF_WAKE_TOKEN_LIFE, WATCH_REQUEST_MAX};
use hf_proto::push::PushOutcome;
use hf_proto::relay::{Route, WatchCreated, WatchRequest};

use super::{ClientIp, read_body, request_hash, request_target};
use crate::error::ApiError;
use crate::push::push;
use crate::state::State;
use crate::watches::NewWatch;

/// The route.
pub fn routes() -> Router<Arc<State>> {
    Router::new().route("/v1/watch/{mailbox}", post(watch))
}

async fn watch(AxumState(state): AxumState<Arc<State>>, req: Request) -> Response {
    watch_inner(&state, req)
        .await
        .unwrap_or_else(IntoResponse::into_response)
}

async fn watch_inner(state: &Arc<State>, req: Request) -> Result<Response, ApiError> {
    let Ok(Route::Watch(mailbox)) = Route::parse(&request_target(&req)) else {
        return Err(Error::NotFound.into());
    };
    // Accepted whatever the token and whether the mailbox is live or not, so the answer tells neither (rule 4):
    // a watch on a hash the mailbox never registers never fires and expires.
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
    let id = state.watches.add(NewWatch {
        mailbox,
        hash,
        token,
        notice: watch.notice,
        expires,
        ip: state.limits.ip_tag(ip, now)?,
        subscriber: state.limits.subscriber_tag(ip, now)?,
    })?;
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

/// Fires again, at most every 10 minutes each, the watches of mailboxes that are live and still register the
/// watched token hash (rule 3); the sweeper calls it once a minute.
pub fn retry(state: &Arc<State>) {
    for (mailbox, hash) in state.watches.keys() {
        if state.token_live(&mailbox, &hash) {
            fire(state, &mailbox, &[hash]);
        }
    }
}

/// The mailbox `mailbox` registered token `hashes`: sends the watchers' wake tokens to `hf-push`. It deletes
/// a watch on outcome 1, 2, 4 or 6; otherwise it stays to be tried again (rule 3). A watch that finds no push
/// permit was not tried and is due again at the next [`retry`].
pub fn fire(state: &Arc<State>, mailbox: &Id16, hashes: &[Hash32]) {
    for (id, request) in state.watches.due(mailbox, hashes, state.clock.now()) {
        let Ok(permit) = state.push_permits.clone().try_acquire_owned() else {
            state.watches.untry(&id);
            continue;
        };
        let state = state.clone();
        tokio::spawn(async move {
            let outcome = push(&state.config, &request).await;
            drop(permit);
            let settled = matches!(
                outcome,
                Ok(PushOutcome::Sent
                    | PushOutcome::Expired
                    | PushOutcome::Undecryptable
                    | PushOutcome::WrongUse)
            );
            if settled {
                state.watches.finish(&id);
            }
        });
    }
}
