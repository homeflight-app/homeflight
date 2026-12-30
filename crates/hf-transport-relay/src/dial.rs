//! Opens a WebSocket to a relay whose name has several addresses, of which some may not answer.

use std::collections::VecDeque;
use std::io::{Error as IoError, ErrorKind};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use futures_util::stream::FuturesUnordered;
use rustls::ClientConfig;
use tokio::net::{TcpStream, lookup_host};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Error;
use tokio_tungstenite::tungstenite::handshake::client::Request;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::{Connector, MaybeTlsStream, WebSocketStream, client_async_tls_with_config};

/// How long an address has to answer before the next one is tried beside it (RFC 8305; `reqwest` waits
/// the same).
const APART: Duration = Duration::from_millis(300);

/// Opens the `ws://` or `wss://` URL of `request` on the first of its host's addresses that answers. The
/// caller bounds the time of the whole.
///
/// # Errors
/// Those of the name, of the last address that refused, of TLS and of the upgrade.
pub async fn websocket(
    request: Request,
    limits: WebSocketConfig,
    tls: Arc<ClientConfig>,
) -> Result<WebSocketStream<MaybeTlsStream<TcpStream>>, Error> {
    let uri = request.uri();
    let host = uri.host().unwrap_or_default();
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let secure = uri.scheme_str() == Some("wss");
    let port = uri.port_u16().unwrap_or(if secure { 443 } else { 80 });
    let addresses = in_turns(lookup_host((host, port)).await?);
    let socket = first_to_answer(addresses).await?;
    socket.set_nodelay(true)?;
    let tls = Some(Connector::Rustls(tls));
    let (ws, _) = client_async_tls_with_config(request, socket, Some(limits), tls).await?;
    Ok(ws)
}

/// The addresses in the system's order, the two families in turns: a family that does not answer delays
/// the other once and not once for each of its addresses.
fn in_turns(all: impl Iterator<Item = SocketAddr>) -> VecDeque<SocketAddr> {
    let mut all = all.peekable();
    let v6 = all.peek().is_some_and(SocketAddr::is_ipv6);
    let (first, mut other): (VecDeque<_>, VecDeque<_>) = all.partition(|a| a.is_ipv6() == v6);
    let mut turns: VecDeque<_> = first
        .into_iter()
        .flat_map(|a| [Some(a), other.pop_front()])
        .flatten()
        .collect();
    turns.append(&mut other);
    turns
}

/// Connects to one address after another, [`APART`] or as soon as one fails; the first that answers wins
/// and the others are closed.
async fn first_to_answer(mut addresses: VecDeque<SocketAddr>) -> Result<TcpStream, IoError> {
    let mut tries = FuturesUnordered::new();
    let mut failed = IoError::from(ErrorKind::NotFound);
    loop {
        if let Some(address) = addresses.pop_front() {
            tries.push(TcpStream::connect(address));
        }
        let last = addresses.is_empty();
        let wait = if last { Duration::MAX } else { APART };
        match timeout(wait, tries.next()).await {
            Ok(Some(Ok(socket))) => return Ok(socket),
            Ok(Some(Err(error))) => failed = error,
            Ok(None) => return Err(failed),
            Err(_) => {}
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_families_take_turns_and_the_systems_order_stays() {
        let turns = |all: &[&str]| -> Vec<String> {
            let all: Vec<SocketAddr> = all.iter().map(|a| a.parse().unwrap()).collect();
            let turns = in_turns(all.into_iter());
            turns.iter().map(ToString::to_string).collect()
        };
        let six = ["[::1]:1", "[::2]:1", "[::3]:1"];
        let four = ["1.1.1.1:1", "2.2.2.2:1"];
        assert_eq!(
            turns(&[six[0], six[1], six[2], four[0]]),
            [six[0], four[0], six[1], six[2]]
        );
        let already = [four[0], six[0], four[1], six[1]];
        assert_eq!(turns(&already), already);
        assert_eq!(turns(&four), four);
        assert_eq!(turns(&[]), [""; 0]);
    }

    #[tokio::test]
    async fn an_address_that_refuses_is_followed_at_once_and_is_the_error_when_alone() {
        let good = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let good = good.local_addr().map(|a| (good, a)).unwrap();
        // Nobody listens on a port that was just given back.
        let gone = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let refuses = gone.local_addr().unwrap();
        drop(gone);
        #[cfg(not(windows))]
        let start = tokio::time::Instant::now();
        let both = first_to_answer([refuses, good.1].into()).await.unwrap();
        assert_eq!(both.peer_addr().unwrap(), good.1);
        #[cfg(not(windows))] // Windows itself insists for two seconds on a port that refuses.
        assert!(start.elapsed() < APART, "{:?}", start.elapsed());
        let alone = first_to_answer([refuses].into()).await.unwrap_err();
        assert_eq!(alone.kind(), ErrorKind::ConnectionRefused);
    }
}
