//! `GET /v1/capabilities` (§8.13).

use std::sync::Arc;

use axum::Router;
use axum::extract::State as AxumState;
use axum::http::header;
use axum::response::IntoResponse;
use axum::routing::get;

use crate::state::State;

/// The route.
pub fn routes() -> Router<Arc<State>> {
    Router::new().route("/v1/capabilities", get(capabilities))
}

async fn capabilities(AxumState(state): AxumState<Arc<State>>) -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "application/cbor"),
            (header::CACHE_CONTROL, "max-age=3600"),
        ],
        state.keys.capabilities.clone(),
    )
}
