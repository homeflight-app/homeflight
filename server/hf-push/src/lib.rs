//! `hf-push` (wire.md §11.3): opens wake tokens and sends the fixed wake push to APNs or FCM. It keeps
//! nothing but RAM counters keyed by hashes and logs no body, token or identifier.

pub mod apns;
pub mod auth;
pub mod cache;
pub mod config;
pub mod fcm;
pub mod limits;
pub mod provider;
mod setup;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use hf_crypto::push::{PushSecret, open_wake_token};
use hf_proto::limits::PUSH_REQUEST_MAX;
use hf_proto::push::{PushOutcome, PushRequest, PushResult, WakeScope};
use tokio::net::TcpListener;
use tracing_subscriber::fmt::MakeWriter;

pub use provider::DEADLINE;
pub use setup::{Built, build};

/// What the handler needs.
pub struct Service {
    secrets: Vec<PushSecret>,
    providers: provider::Providers,
    /// The pushes counted for the limits.
    pub limiter: limits::Limiter,
    auth: Option<auth::Auth>,
}

impl Service {
    /// A service with these wake-token keys and providers, rate-limit tables of `max_tracked` keys, and the
    /// relay's secret (`None` accepts unsigned requests, for development only).
    #[must_use]
    pub fn new(
        secrets: Vec<PushSecret>,
        providers: provider::Providers,
        auth: Option<auth::Auth>,
        max_tracked: usize,
    ) -> Self {
        Service {
            secrets,
            providers,
            limiter: limits::Limiter::new(max_tracked),
            auth,
        }
    }

    /// §11.3: open the token, check it against our apps, check the rate, push within [`DEADLINE`].
    pub async fn handle(&self, request: &PushRequest, now: u64) -> PushOutcome {
        let outcome = self.push(request, now).await;
        outcome.map_or_else(|refused| refused, |()| PushOutcome::Sent)
    }

    async fn push(&self, request: &PushRequest, now: u64) -> Result<(), PushOutcome> {
        let body = open_wake_token(request, &self.secrets, now)?;
        let canonical = self.providers.canonical(&body);
        let token = canonical.ok_or(PushOutcome::ProviderError)?;
        let relation = match &body.scope {
            WakeScope::Relation { relation, .. } => Some(relation),
            WakeScope::SelfToken => None,
        };
        let limiter = &self.limiter;
        let reservation = limiter.reserve(body.service, &token, relation, now)?;
        let started = AtomicBool::new(false);
        let sending = self
            .providers
            .send(&body, &token, request.notice.as_deref(), &started);
        match tokio::time::timeout(DEADLINE, sending).await {
            Ok(provider::Outcome::Sent) => {
                limiter.sent(&reservation);
                return Ok(());
            }
            Ok(provider::Outcome::Rejected) => limiter.rejected(&reservation),
            Ok(provider::Outcome::Failed) => limiter.failed(&reservation),
            // Cancelled at the deadline: counted only if the request to the provider had started.
            Err(_) if started.load(Ordering::Relaxed) => {}
            Ok(provider::Outcome::Unavailable) | Err(_) => limiter.unavailable(&reservation),
        }
        Err(PushOutcome::ProviderError)
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

async fn push(
    State(service): State<Arc<Service>>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    let now = now();
    if let Some(auth) = &service.auth {
        let header = headers.get("hf-push-auth").and_then(|v| v.to_str().ok());
        if !auth.check(header, uri.path(), &body, now) {
            tracing::warn!("push request not authenticated");
            return StatusCode::UNAUTHORIZED.into_response();
        }
    }
    let Ok(request) = PushRequest::decode(&body) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let outcome = service.handle(&request, now).await;
    tracing::info!(outcome = outcome.code(), "push");
    let answer = PushResult {
        outcome,
        ext: hf_proto::common::Ext::default(),
    }
    .encode();
    ([(header::CONTENT_TYPE, "application/cbor")], answer).into_response()
}

/// The router: `POST /push`.
pub fn router(service: Arc<Service>) -> Router {
    Router::new()
        .route("/push", post(push))
        .layer(DefaultBodyLimit::max(
            usize::try_from(PUSH_REQUEST_MAX).unwrap_or(8192),
        ))
        .with_state(service)
}

/// The log setup of the binary: plain lines at `INFO` and above for every crate, so that no dependency's debug
/// line (`reqwest` logs URLs, which hold an APNs device token) is written.
pub fn log_subscriber<W>(writer: W) -> impl tracing::Subscriber + Send + Sync
where
    W: for<'a> MakeWriter<'a> + Send + Sync + 'static,
{
    tracing_subscriber::fmt()
        .with_writer(writer)
        .with_ansi(false)
        .with_max_level(tracing::Level::INFO)
        .finish()
}

/// Seconds a request under way has to end once the service is asked to stop: Podman kills after 10.
const ENDING: Duration = Duration::from_secs(5);

/// Serves on `listener` until it fails or `stop` comes, deleting once a minute what no longer counts for the
/// limits.
///
/// # Errors
/// The I/O error of the server.
pub async fn serve(
    listener: TcpListener,
    service: Arc<Service>,
    stop: impl Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    let (stopping, stopped) = tokio::sync::oneshot::channel();
    let stop = async move {
        stop.await;
        _ = stopping.send(());
    };
    let sweeper = service.clone();
    let sweep = async move {
        let mut tick = tokio::time::interval(Duration::from_mins(1));
        loop {
            tick.tick().await;
            sweeper.limiter.sweep(now());
        }
    };
    tokio::select! {
        done = axum::serve(listener, router(service)).with_graceful_shutdown(stop).into_future() => done,
        () = async { _ = stopped.await; tokio::time::sleep(ENDING).await } => Ok(()),
        () = sweep => Ok(()),
    }
}
