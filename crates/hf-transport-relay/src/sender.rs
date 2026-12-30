//! Sending through a relay that is not this device's own: the pipe, presence and the card query need only
//! the peer's send token, so there is no registration, no live connection and no key of this device.

use std::time::Duration;

use hf_crypto::ids;
use hf_crypto::keys::{MailboxKey, NodeKey};
use hf_proto::common::Id16;
use hf_proto::limits::PAIR_RELAY_BYTES_MAX;
use hf_proto::relay::{QuotaStatusHeader, Route, format_hash_header};
use tokio::io::AsyncRead;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use crate::config::{RelayConfig, RelayKeys};
use crate::core::Core;
use crate::dial::websocket;
use crate::error::ClientError;

/// The pairing channel (`WS /v1/pair/{nameplate}`), whose frames the caller exchanges.
pub type PairChannel = WebSocketStream<MaybeTlsStream<TcpStream>>;
/// Longest wait to open a pairing channel.
const PAIR_CONNECT: Duration = Duration::from_secs(15);

/// A sender's view of another device's relay.
pub struct RelaySender {
    core: Core,
}

impl RelaySender {
    /// A sender to the relay of `config`; nothing is connected until a call.
    ///
    /// # Errors
    /// `Insecure` for a URL that is not `https://` without `dev`, or a TLS setup that fails.
    pub fn new(config: RelayConfig) -> Result<Self, ClientError> {
        let keys = RelayKeys {
            // Unused: what a sender asks carries the send token and no signature.
            mailbox: MailboxKey::from_seed(&[0; 32]),
            node: NodeKey::from_seed(&[0; 32]),
        };
        Ok(RelaySender {
            core: Core::new(config, keys, None)?,
        })
    }

    /// Posts a watch on `mailbox` (§8.7): `body` is an encoded `watch-request`; returns the `expires`
    /// the relay accepted.
    ///
    /// # Errors
    /// `Relay` with `RateLimited` over the relay's limits, and transport errors.
    pub async fn watch(
        &self,
        mailbox: &Id16,
        send_token: &[u8; 16],
        body: Vec<u8>,
    ) -> Result<u64, ClientError> {
        let relay_token = ids::relay_token(send_token);
        self.core.watch(*mailbox, &relay_token, body).await
    }

    /// As [`crate::RelayClient::send_object`].
    ///
    /// # Errors
    /// The same.
    pub async fn send_object<R: AsyncRead + Send + Unpin + 'static>(
        &self,
        mailbox: &Id16,
        transfer: &Id16,
        n: u64,
        send_token: &[u8; 16],
        length: u64,
        reader: R,
    ) -> Result<Option<QuotaStatusHeader>, ClientError> {
        let target = (*mailbox, *transfer, n);
        self.core
            .send_object(target, send_token, length, reader)
            .await
    }

    /// As [`crate::RelayClient::presence`].
    ///
    /// # Errors
    /// The same.
    pub async fn presence(
        &self,
        mailbox: &Id16,
        send_token: &[u8; 16],
    ) -> Result<Option<QuotaStatusHeader>, ClientError> {
        let relay_token = ids::relay_token(send_token);
        self.core.presence(*mailbox, &relay_token).await
    }

    /// As [`crate::RelayClient::card_query`].
    ///
    /// # Errors
    /// The same.
    pub async fn card_query(
        &self,
        mailbox: &Id16,
        send_token: &[u8; 16],
        device: &Id16,
    ) -> Result<Option<Vec<u8>>, ClientError> {
        let relay_token = ids::relay_token(send_token);
        let route = Route::CardQuery(*mailbox, *device);
        self.core.query(route, &relay_token).await
    }

    /// `GET /v1/wake-token/{mailbox}?for={device}` (§8.9): as [`Self::card_query`], for wake tokens.
    ///
    /// # Errors
    /// The same.
    pub async fn wake_token_query(
        &self,
        mailbox: &Id16,
        send_token: &[u8; 16],
        device: &Id16,
    ) -> Result<Option<Vec<u8>>, ClientError> {
        let relay_token = ids::relay_token(send_token);
        let route = Route::WakeTokenQuery(*mailbox, *device);
        self.core.query(route, &relay_token).await
    }

    /// Posts a pair watch on an invite's `nameplate` (§9.2 rule 6): `body` is an encoded
    /// `watch-request`; `token` is the watch's token, which the channel connection also sends in
    /// `HF-Token`; returns the `expires` the relay accepted.
    ///
    /// # Errors
    /// `Relay` with `NameplateUsed` for another token's watch or `RateLimited`, and transport errors.
    pub async fn pair_watch(
        &self,
        nameplate: &str,
        token: &[u8; 16],
        body: Vec<u8>,
    ) -> Result<u64, ClientError> {
        let relay_token = ids::relay_token(token);
        self.core.pair_watch(nameplate, &relay_token, body).await
    }

    /// Opens the invitation's channel `WS /v1/pair/{nameplate}` (§9.2 rule 5) carrying the watch's
    /// `HF-Token` header, so the relay does not wake the inviter's own connection.
    ///
    /// # Errors
    /// `Insecure` for a URL that is not `https://` without `dev`, `Protocol` for the URL, and
    /// transport errors.
    pub async fn pair_channel(
        &self,
        nameplate: &str,
        token: &[u8; 16],
    ) -> Result<PairChannel, ClientError> {
        let relay_token = ids::relay_token(token);
        let base = self.core.config.url.trim_end_matches('/');
        let scheme = match base.strip_prefix("https://") {
            Some(rest) => format!("wss://{rest}"),
            None => match base.strip_prefix("http://") {
                Some(rest) if self.core.config.dev => format!("ws://{rest}"),
                _ => return Err(ClientError::Insecure),
            },
        };
        let url = format!("{scheme}/v1/pair/{nameplate}");
        let mut req = url
            .into_client_request()
            .map_err(|_| ClientError::Protocol)?;
        let header = format_hash_header(&relay_token);
        req.headers_mut().insert(
            "HF-Token",
            header.parse().map_err(|_| ClientError::Protocol)?,
        );
        let max = usize::try_from(PAIR_RELAY_BYTES_MAX).unwrap_or(65600) + 7;
        let config = WebSocketConfig::default()
            .max_message_size(Some(max))
            .max_frame_size(Some(max));
        let attempt = websocket(req, config, self.core.tls.clone());
        tokio::time::timeout(PAIR_CONNECT, attempt)
            .await
            .map_err(|_| ClientError::Transport)?
            .map_err(|_| ClientError::Transport)
    }

    /// Wakes the owner of `mailbox` (§8.8): `body` is an encoded `wake-request`.
    ///
    /// # Errors
    /// `Relay` with `Expired`, `RateLimited` or `PushFailed` as the relay answers, and transport errors.
    pub async fn wake(
        &self,
        mailbox: &Id16,
        send_token: &[u8; 16],
        body: Vec<u8>,
    ) -> Result<(), ClientError> {
        let relay_token = ids::relay_token(send_token);
        self.core.wake(*mailbox, &relay_token, body).await
    }
}
