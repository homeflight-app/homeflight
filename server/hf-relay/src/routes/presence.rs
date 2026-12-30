//! `HEAD /v1/presence/{mailbox}` (§8.11): whether a sender's token is good, and the receiver's quota.

use std::sync::Arc;

use axum::Router;
use axum::extract::{Request, State as AxumState};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::head;
use hf_crypto::ids;
use hf_proto::Error;
use hf_proto::relay::{Route, parse_hash_header};

use crate::error::ApiError;
use crate::quota::Payer;
use crate::state::State;

/// The route.
pub fn routes() -> Router<Arc<State>> {
    Router::new().route("/v1/presence/{mailbox}", head(presence))
}

async fn presence(AxumState(state): AxumState<Arc<State>>, req: Request) -> Response {
    let not_found = || ApiError::from(Error::NotFound).into_response();
    let target = req
        .uri()
        .path_and_query()
        .map_or_else(|| req.uri().path(), |p| p.as_str());
    let Ok(Route::Presence(mailbox)) = Route::parse(target) else {
        return not_found();
    };
    let hash = req
        .headers()
        .get("hf-token")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| parse_hash_header(v).ok())
        .map(|t| ids::token_hash(&t));
    if hash.is_none_or(|h| !state.token_live(&mailbox, &h)) {
        return not_found();
    }
    let now = state.clock.now();
    let status = state.quota.status(&Payer::free(mailbox), now);
    let mut response = StatusCode::OK.into_response();
    if let Ok(v) = status.format().parse() {
        response.headers_mut().insert("hf-quota-status", v);
    }
    response
}
