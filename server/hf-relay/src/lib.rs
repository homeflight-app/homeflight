//! `hf-relay`: the relay server (wire.md §8). Stateless: everything lives in RAM.

pub mod config;
pub mod counters;
pub mod error;
pub mod keys;
pub mod limits;
pub mod pairs;
pub mod places;
pub mod push;
pub mod quota;
pub mod routes;
pub mod state;
pub mod store;
#[cfg(any(target_os = "linux", target_os = "android"))]
mod unsent;
pub mod watches;

use std::sync::Arc;
use std::time::Duration;

use state::State;
use tokio::net::TcpListener;

/// Seconds a request under way has to end once the relay is asked to stop: Podman kills after 10.
const ENDING: Duration = Duration::from_secs(5);

/// The lock of `m`, also after a panic: nothing here leaves a table half written.
pub(crate) fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// [`serve_until`] the process ends.
///
/// # Errors
/// The I/O error that stopped the server.
pub async fn serve(listener: TcpListener, state: Arc<State>) -> std::io::Result<()> {
    serve_until(listener, state, std::future::pending()).await
}

/// Serves the relay on `listener` until `stop`, sweeping expired state once a minute. Live connections do not
/// hold it: they end with the process, and the devices come back by themselves.
///
/// # Errors
/// The I/O error that stopped the server.
pub async fn serve_until(
    listener: TcpListener,
    state: Arc<State>,
    stop: impl Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    let (stopping, stopped) = tokio::sync::oneshot::channel();
    let stop = async move {
        stop.await;
        _ = stopping.send(());
    };
    let sweeper = state.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_mins(1));
        loop {
            tick.tick().await;
            sweeper.sweep();
            routes::watch::retry(&sweeper);
        }
    });
    let send = Duration::from_secs(state.config.timing.send_secs);
    let app = routes::router(state);
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let server = unsent::serve(listener, app, send, stop);
    // The relay runs on Linux; elsewhere it serves the tests of its clients.
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let server = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(stop)
    .into_future();
    tokio::select! {
        done = server => done,
        () = async { _ = stopped.await; tokio::time::sleep(ENDING).await } => Ok(()),
    }
}
