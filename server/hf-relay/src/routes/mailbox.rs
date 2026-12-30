//! `/v1/mailbox/...` (§8.10): objects held for an offline owner. Without `mailbox.enabled` every route
//! answers `404` with an empty body.

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State as AxumState};
use axum::http::{Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use hf_proto::Error;
use hf_proto::common::Id16;
use hf_proto::envelope::chunk::object_max;
use hf_proto::limits::LIVE_MESSAGE_MAX;
use hf_proto::relay::{MailboxList, Route, TokenUpdate};

use super::{owner, read_body, request_hash, request_target};
use crate::error::ApiError;
use crate::state::State;

/// The routes: all of them when enabled, a `404` for the whole prefix otherwise.
pub fn routes(enabled: bool) -> Router<Arc<State>> {
    let handler = if enabled { any(serve) } else { any(missing) };
    Router::new()
        .route("/v1/mailbox", handler.clone())
        .route("/v1/mailbox/{*rest}", handler)
}

async fn missing() -> Response {
    StatusCode::NOT_FOUND.into_response()
}

async fn serve(AxumState(state): AxumState<Arc<State>>, req: Request) -> Response {
    let Ok(route) = Route::parse(&request_target(&req)) else {
        return ApiError::from(Error::NotFound).into_response();
    };
    dispatch(&state, route, req).await.unwrap_or_else(|e| {
        let mut response = e.into_response();
        if e.code == Error::QuotaExceeded {
            *response.status_mut() = StatusCode::INSUFFICIENT_STORAGE;
        }
        response
    })
}

async fn dispatch(state: &Arc<State>, route: Route, req: Request) -> Result<Response, ApiError> {
    let method = req.method().clone();
    match (route, method) {
        (Route::MailboxTokens(m), Method::POST) => tokens(state, m, req).await,
        (Route::MailboxObject(m, t, n), Method::PUT) => put(state, (m, t, n), req).await,
        (Route::MailboxList(m), Method::GET) => {
            owned(state, "GET", &req, &[], &m)?;
            let list = MailboxList(state.store.list(&m));
            Ok(bytes(list.encode(), "application/cbor"))
        }
        (Route::MailboxObject(m, t, n), Method::GET) => {
            owned(state, "GET", &req, &[], &m)?;
            let data = state.store.get(&m, &(t, n)).ok_or(Error::NotFound)?;
            Ok(bytes(data, "application/octet-stream"))
        }
        (Route::MailboxTransfer(m, t), Method::DELETE) => {
            owned(state, "DELETE", &req, &[], &m)?;
            state.store.delete(&m, &t)?;
            Ok(StatusCode::NO_CONTENT.into_response())
        }
        _ => Err(Error::NotFound.into()),
    }
}

fn bytes(body: impl Into<Body>, content_type: &'static str) -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, content_type)],
        body.into(),
    )
        .into_response()
}

fn owned(
    state: &State,
    method: &str,
    req: &Request,
    body: &[u8],
    m: &Id16,
) -> Result<(), ApiError> {
    owner::authenticate(state, method, req.uri(), req.headers(), body, m)
}

async fn tokens(state: &Arc<State>, mailbox: Id16, req: Request) -> Result<Response, ApiError> {
    let (uri, headers) = (req.uri().clone(), req.headers().clone());
    let body = read_body(state, req, LIVE_MESSAGE_MAX).await?;
    owner::authenticate(state, "POST", &uri, &headers, &body, &mailbox)?;
    state
        .store
        .update_tokens(mailbox, &TokenUpdate::decode(&body)?)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn put(
    state: &Arc<State>,
    key: (Id16, Id16, u64),
    req: Request,
) -> Result<Response, ApiError> {
    let (mailbox, transfer, n) = key;
    let hash = request_hash(req.headers()).ok_or(Error::NotFound)?;
    let known = state.is_registered(&mailbox)
        && (state.token_live(&mailbox, &hash) || state.store.token_known(&mailbox, &hash));
    if !known {
        return Err(Error::NotFound.into());
    }
    let max = object_max(n).min(state.config.mailbox.transfer_max);
    // The caps are judged on the declared length before a byte is read; `put` judges them again.
    let declared = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|n| *n <= max);
    if let Some(size) = declared {
        state.store.room(&mailbox, &(transfer, n), &hash, size)?;
    }
    let body = read_body(state, req, max).await?;
    state
        .store
        .put_by(mailbox, (transfer, n), hash, body, state.clock.now())?;
    Ok(StatusCode::CREATED.into_response())
}
