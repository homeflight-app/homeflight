//! The client handle: live connection, token registration, quota and the pipe.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use hf_crypto::ids;
use hf_crypto::keys::{MailboxKey, NodeKey};
use hf_proto::common::{Hash32, Id16};
use hf_proto::relay::{
    Capabilities, QueryReply, QuotaStatus, QuotaStatusHeader, Route, TokenUpdate,
};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

use crate::config::{RelayConfig, RelayKeys};
use crate::core::{ConnectionState, Core, lock};
use crate::error::ClientError;
use crate::handshake::{Opened, open};
use crate::live::{Command, Event, run};
use crate::pipe::Received;

/// Events the app may be behind in its channel before the live task keeps a backlog (see `live::serve`).
const EVENT_BACKLOG: usize = 256;

/// A device's client of one relay. Dropping it ends the live connection.
pub struct RelayClient {
    core: Arc<Core>,
    cmds: mpsc::UnboundedSender<Command>,
    stop: Arc<AtomicBool>,
    task: JoinHandle<()>,
}

impl RelayClient {
    /// Connects, registers the mailbox (with a proof of work) and returns
    /// once the relay has welcomed this device. After that the client reconnects by itself, with backoff and
    /// jitter, and registers the token hashes again each time. Live frames arrive on the returned receiver.
    ///
    /// # Errors
    /// The error of the first connection attempt; a relay with proof-of-work parameters above the caps is
    /// `Protocol`.
    pub async fn connect(
        config: RelayConfig,
        keys: RelayKeys,
    ) -> Result<(RelayClient, mpsc::Receiver<Event>), ClientError> {
        let core = Arc::new(Core::new(config, keys, None)?);
        let stop = Arc::new(AtomicBool::new(false));
        let first = open(&core, &stop).await?;
        Ok(spawn(core, stop, Some(first)))
    }

    /// Starts the client without waiting for its first connection; `tokens` go in its first hello.
    /// Every error of that first try enters the same reconnect loop as after a cut; only closing or
    /// dropping the client ends it.
    ///
    /// # Errors
    /// What [`RelayClient::connect`] checks before connecting: `Insecure` or `Protocol`.
    pub fn connect_background(
        config: RelayConfig,
        keys: RelayKeys,
        tokens: &[Hash32],
    ) -> Result<(RelayClient, mpsc::Receiver<Event>), ClientError> {
        let core = Arc::new(Core::new(config, keys, None)?);
        lock(&core.tokens).extend(tokens.iter().copied());
        let stop = Arc::new(AtomicBool::new(false));
        Ok(spawn(core, stop, None))
    }

    /// Adds and removes the token hashes this mailbox accepts (§8.2). They are kept and registered again
    /// on every reconnect: the relay forgets them when the connection ends.
    pub fn register_tokens(&self, add: &[Hash32], remove: &[Hash32]) {
        {
            let mut held = lock(&self.core.tokens);
            held.extend(add.iter().copied());
            for h in remove {
                held.remove(h);
            }
        }
        let update = TokenUpdate {
            add: add.to_vec(),
            remove: remove.to_vec(),
            ..TokenUpdate::default()
        };
        _ = self.cmds.send(Command::Tokens(update));
    }

    /// `PUT`s object `n` of `transfer` into `mailbox`'s pipe: `length` bytes of `reader`, streamed.
    /// Returns the receiver's `HF-Quota-Status` when the relay sent one.
    ///
    /// # Errors
    /// The relay's error (`QuotaExceeded` carries the quota status and the reset), `Object` when `reader`
    /// fails or ends early, `Transport` when the connection fails.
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

    /// `GET`s object `n` of `transfer` from this device's own pipe into `out`. `sender` is the hash of the
    /// send token the sender uses, when the sender may not be connected yet; without it the object was offered,
    /// and one that is not at the relay any more is `NotFound` within seconds.
    ///
    /// # Errors
    /// The relay's error, `Object` when `out` fails, `Protocol` when the body is not as long as announced.
    pub async fn recv_object<W: AsyncWrite + Unpin>(
        &self,
        transfer: &Id16,
        n: u64,
        sender: Option<Hash32>,
        out: &mut W,
    ) -> Result<Received, ClientError> {
        self.core.recv_object(transfer, n, sender, out).await
    }

    /// Answers a relay `query` (§8.9): `head` is the reply body, `None` refuses.
    pub fn query_reply(&self, id: u64, head: Option<Vec<u8>>) {
        let reply = QueryReply {
            id,
            head,
            ..QueryReply::default()
        };
        _ = self.cmds.send(Command::QueryReply(reply));
    }

    /// `GET /v1/card/{mailbox}?for={device}` with the peer's send token: the live device's reply
    /// bytes, or `None` when it is not live, refuses, or does not answer in time (the relay says 404).
    ///
    /// # Errors
    /// `Protocol` when the reply is above the head limit, `RateLimited` and transport errors.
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

    /// The network may have come back, or the process woken: a wait for the next try ends, a try has 5 s for
    /// the step it is in before a new one takes its place, and a connection that seems up has 5 s to answer a
    /// ping. Cheap to call often: there is one ping or one try at a time, and what the relay asks to wait is
    /// waited.
    pub fn look_now(&self) {
        _ = self.cmds.send(Command::Look);
    }

    /// Whether the live connection is up now: false before the first welcome and while reconnecting.
    #[must_use]
    pub fn connected(&self) -> bool {
        *self.core.connection.borrow() == ConnectionState::Up
    }

    /// Watches the live connection's state; it starts as [`ConnectionState::Connecting`].
    #[must_use]
    pub fn connection(&self) -> watch::Receiver<ConnectionState> {
        self.core.connection.subscribe()
    }

    /// The last quota status the relay sent on the live connection.
    #[must_use]
    pub fn quota_status(&self) -> Option<QuotaStatus> {
        lock(&self.core.quota).clone()
    }

    /// The URL of the `iroh-relay` the relay announced when this device last registered (§8.13), as it came:
    /// check it before use.
    #[must_use]
    pub fn iroh_relay(&self) -> Option<String> {
        lock(&self.core.iroh_relay).clone()
    }

    /// Whether `mailbox` is connected and takes `send_token` (§8.11), and its quota: `None` when not.
    ///
    /// # Errors
    /// `RateLimited` and transport errors.
    pub async fn presence(
        &self,
        mailbox: &Id16,
        send_token: &[u8; 16],
    ) -> Result<Option<QuotaStatusHeader>, ClientError> {
        let relay_token = ids::relay_token(send_token);
        self.core.presence(*mailbox, &relay_token).await
    }

    /// Ends the live connection and the reconnecting, also while others hold this client; their requests under
    /// way go on. Else it and the next client of this mailbox would take it from each other in turns.
    pub fn leave(&self) {
        self.stop.store(true, Ordering::Relaxed);
        _ = self.cmds.send(Command::Close);
    }

    /// [`RelayClient::leave`], and waits for the connection to end.
    pub async fn close(self) {
        self.leave();
        let mut task = self.task;
        if tokio::time::timeout(Duration::from_secs(5), &mut task)
            .await
            .is_err()
        {
            task.abort();
        }
    }
}

/// The client handle and its live task, from a first connection or without one.
fn spawn(
    core: Arc<Core>,
    stop: Arc<AtomicBool>,
    first: Option<Opened>,
) -> (RelayClient, mpsc::Receiver<Event>) {
    let (cmds, rx) = mpsc::unbounded_channel();
    let (events, events_rx) = mpsc::channel(EVENT_BACKLOG);
    let task = tokio::spawn(run(core.clone(), first, rx, events, stop.clone()));
    (
        RelayClient {
            core,
            cmds,
            stop,
            task,
        },
        events_rx,
    )
}

/// `GET /v1/capabilities` with the client's TLS rules, timeouts and redirect policy, without
/// registering; `resolve` overrides where `host` connects.
///
/// # Errors
/// `Insecure` for a URL that is not `https://` without `dev`; `Transport` when unreachable;
/// `Status`/`Relay` for a failed answer; `Protocol` when the body does not decode.
pub async fn capabilities(
    config: RelayConfig,
    resolve: Option<(&str, SocketAddr)>,
) -> Result<Capabilities, ClientError> {
    let keys = RelayKeys {
        // Unused: GET /v1/capabilities is unauthenticated.
        mailbox: MailboxKey::from_seed(&[0; 32]),
        node: NodeKey::from_seed(&[0; 32]),
    };
    Core::new(config, keys, resolve)?.capabilities().await
}
