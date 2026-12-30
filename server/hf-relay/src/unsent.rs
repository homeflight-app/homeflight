//! What holds the data a pipe has in the kernel and has not sent: only Linux can say so.

use std::net::SocketAddr;
use std::os::fd::{AsFd, OwnedFd};
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::connect_info::Connected;
use axum::extract::{ConnectInfo, Request, State};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::Response;
use axum::serve::IncomingStream;
use socket2::SockRef;
use tokio::net::TcpListener;

/// The most bytes of a pipe the kernel holds before sending them. It would take 4 MiB, and say there is room
/// again only once about a third of that is free: with a slow `GET` that is longer than `timing.send_secs`,
/// and the pipe took it for a receiver that had left. What is on its way to a fast one has no such limit.
const UNSENT_MAX: u32 = 128 * 1024;

/// The other end of a connection, and a second handle of its socket.
#[derive(Clone)]
struct Client {
    addr: SocketAddr,
    socket: Option<Arc<OwnedFd>>,
}

impl Connected<IncomingStream<'_, TcpListener>> for Client {
    fn connect_info(stream: IncomingStream<'_, TcpListener>) -> Self {
        Client {
            addr: *stream.remote_addr(),
            socket: stream.io().as_fd().try_clone_to_owned().ok().map(Arc::new),
        }
    }
}

/// Holds the connection of a pipe to [`UNSENT_MAX`], and closes it when its client takes nothing for six times
/// `send`: until then what waits to be written keeps its memory, also after the `PUT` has ended. A pairing
/// counts on the kernel's own limits, and a proxy uses one connection for both, so each request sets them.
async fn limit_unsent(
    State(send): State<Duration>,
    ConnectInfo(client): ConnectInfo<Client>,
    mut req: Request,
    next: Next,
) -> Response {
    let pipe = req.uri().path().starts_with("/v1/pipe/");
    if let Some(socket) = &client.socket {
        // `u32::MAX` is no limit; 0 would be the system's, which the deployment sets low for Caddy. If this
        // fails a slow `GET` may be cut, and no more.
        _ = SockRef::from(socket).set_tcp_notsent_lowat(if pipe { UNSENT_MAX } else { u32::MAX });
        _ = SockRef::from(socket).set_tcp_user_timeout(pipe.then_some(send * 6));
    }
    req.extensions_mut().insert(ConnectInfo(client.addr));
    next.run(req).await
}

/// Serves `app` with [`limit_unsent`] until `stop`.
pub(crate) async fn serve(
    listener: TcpListener,
    app: Router,
    send: Duration,
    stop: impl Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    let app = app
        .layer(from_fn_with_state(send, limit_unsent))
        .into_make_service_with_connect_info::<Client>();
    axum::serve(listener, app)
        .with_graceful_shutdown(stop)
        .await
}
