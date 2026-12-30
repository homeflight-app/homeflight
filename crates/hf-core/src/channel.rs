//! The relay's rendezvous WebSocket (`WS /v1/pair/{nameplate}` and `WS /v1/pair/code`, §9.3): connects over
//! TLS, or plain with `dev`, reads the relay's frames and sends this side's `pair-msg`s.

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use hf_pairing::Reason;
use hf_proto::pairing::{PairMsg, PairRelayFrame};
use hf_transport_relay::websocket;
use rustls::pki_types::CertificateDer;
use rustls::{ClientConfig, RootCertStore};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use crate::error::Error;
use crate::state::Relay;

/// The open channel.
pub type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Longest wait for the relay to answer a connection or the allocation of a code.
const STEP: Duration = Duration::from_secs(15);
/// Longer than the relay keeps a lone participant (§9.3 rule 3): a longer silence is a dead connection.
pub(crate) const LONE: Duration = Duration::from_mins(11);
/// A `pair-msg` is at most 65535 bytes (§9.3 rule 4) plus its tag, and the relay's `[3, bytes]` frame adds
/// its own: `PAIR_RELAY_BYTES_MAX` (65600) plus seven.
const MAX: usize = 66_000;

/// Trusts the web roots, or only `pinned`, a DER certificate.
fn tls(pinned: Option<&[u8]>) -> Result<Arc<ClientConfig>, Error> {
    let mut roots = RootCertStore::empty();
    match pinned {
        Some(der) => roots
            .add(CertificateDer::from(der.to_vec()))
            .map_err(|_| Error::Tls("the pinned certificate is not valid".into()))?,
        None => roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned()),
    }
    // The deprecation is only about missing post-quantum key exchange, as in `hf-transport-relay`.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|_| Error::Tls("TLS versions".into()))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Arc::new(config))
}

/// The `ws://` or `wss://` URL of a relay path; `http://` only with `dev`.
fn url(relay: &Relay, path: &str) -> Result<String, Error> {
    let base = relay.url.trim_end_matches('/');
    let (scheme, rest) = if let Some(rest) = base.strip_prefix("https://") {
        ("wss", rest)
    } else if let Some(rest) = base.strip_prefix("http://") {
        if !relay.dev {
            return Err(Error::Usage(
                "an http:// relay needs --dev (development only)".into(),
            ));
        }
        ("ws", rest)
    } else {
        return Err(Error::Usage(format!("invalid relay URL: {}", relay.url)));
    };
    Ok(format!("{scheme}://{rest}{path}"))
}

/// Opens `path` on `relay`.
///
/// # Errors
/// `Usage` for a URL the configuration does not allow; `Tls`; `Ws` when the connection fails.
pub async fn connect(relay: &Relay, path: &str) -> Result<Ws, Error> {
    let pinned = relay.pin_cert.as_deref().map(hex::decode).transpose()?;
    let config = tls(pinned.as_deref())?;
    let request = url(relay, path)?
        .into_client_request()
        .map_err(|_| Error::Ws(format!("invalid WebSocket URL: {path}")))?;
    let limits = WebSocketConfig::default()
        .max_message_size(Some(MAX))
        .max_frame_size(Some(MAX));
    tokio::time::timeout(STEP, websocket(request, limits, config))
        .await
        .map_err(|_| Error::Ws("the relay did not answer the connection".into()))?
        .map_err(|e| Error::Ws(format!("relay connection: {e}")))
}

/// The next frame of the relay; contact for the caller's own timers.
///
/// # Errors
/// `Ws` when the socket or the frame fails.
pub async fn next(ws: &mut Ws) -> Result<PairRelayFrame, Error> {
    loop {
        match ws.next().await {
            Some(Ok(Message::Binary(bytes))) => return Ok(PairRelayFrame::decode(&bytes)?),
            Some(Ok(Message::Close(_)) | Err(_)) | None => {
                return Err(Error::Ws("the relay closed the channel".into()));
            }
            Some(Ok(_)) => {}
        }
    }
}

/// Sends one `pair-msg`.
///
/// # Errors
/// `Ws` when the socket fails.
pub async fn send(ws: &mut Ws, msg: &PairMsg) -> Result<(), Error> {
    ws.send(Message::Binary(msg.encode().into()))
        .await
        .map_err(|e| Error::Ws(format!("relay send: {e}")))
}

/// Closes the channel and reads it to its end, so that the last message sent reaches the peer: a socket
/// dropped with unread bytes is reset, and on Windows the relay then loses what it had not read yet.
pub async fn close(mut ws: Ws) {
    let read_out = async {
        if ws.close(None).await.is_ok() {
            while let Some(Ok(_)) = ws.next().await {}
        }
    };
    // A relay that never answers must not keep the end of the pairing from the user.
    let _ = tokio::time::timeout(Duration::from_secs(2), read_out).await;
}

/// The nameplate the relay allocated for a code (§9.3 rule 1).
///
/// # Errors
/// `Ws` when the relay does not allocate one.
pub async fn allocated(ws: &mut Ws) -> Result<String, Error> {
    let frame = tokio::time::timeout(STEP, next(ws))
        .await
        .map_err(|_| Error::Ws("the relay did not assign a code".into()))??;
    match frame {
        PairRelayFrame::Allocated { nameplate, .. } => Ok(nameplate),
        PairRelayFrame::Closed { code, .. } => Err(Error::Closed(code)),
        _ => Err(Error::Ws("the relay did not assign a code".into())),
    }
}

/// Waits until the other participant connects, so that the first `pair-msg` is not dropped (§9.3 rule 3).
///
/// # Errors
/// `Closed` when the relay ends the channel first; `Ws`; `Pair` when it says nothing for [`LONE`].
pub async fn wait_peer(ws: &mut Ws) -> Result<(), Error> {
    let joined = async {
        loop {
            match next(ws).await? {
                PairRelayFrame::PeerJoined(_) => return Ok(()),
                PairRelayFrame::Closed { code, .. } => return Err(Error::Closed(code)),
                _ => {}
            }
        }
    };
    let silent = |_| Err(Error::Pair(Reason::Timeout));
    tokio::time::timeout(LONE, joined)
        .await
        .unwrap_or_else(silent)
}
