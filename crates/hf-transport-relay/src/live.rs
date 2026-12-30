//! The live connection after the welcome: frames to events, commands to frames, reconnect with backoff.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use hf_proto::Error;
use hf_proto::common::Hash32;
use hf_proto::relay::{
    LiveToClient, LiveToRelay, PipeOffer, QueryReply, QuotaStatus, RelayQuery, TokenUpdate,
};
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep_until, timeout};
use tokio_tungstenite::tungstenite::Message;

use crate::core::{ConnectionState, Core, lock};
use crate::error::ClientError;
use crate::handshake::{Opened, Ws, decode, hashes_per_frame, open, send_frame, step};
use crate::look::{ANSWER, PING, Pace, Probe, hung};

/// Nothing heard from the relay for this long: the connection is dead (the relay pings every few seconds).
const IDLE: Duration = Duration::from_secs(90);

/// How far the app may fall behind the socket. Past this the connection ends as `Lost` (the app is
/// stuck; the relay stops offering) and the backlog stays for the next connection.
const MAX_BACKLOG: usize = 1024;

/// What the live connection tells the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Registered and welcomed, on the first connection and after each reconnect.
    Connected(QuotaStatus),
    /// The connection ended; the client is reconnecting.
    Disconnected,
    /// A sender is waiting on the pipe: `GET` it (§8.6 rule 4).
    PipeOffer(PipeOffer),
    /// A wake-token or card query to answer (§8.9).
    Query(RelayQuery),
    /// The quota changed.
    QuotaStatus(QuotaStatus),
    /// The relay sent an `error` frame.
    Error(Error),
}

pub(crate) enum Command {
    Tokens(TokenUpdate),
    QueryReply(QueryReply),
    Look,
    Close,
}

pub(crate) type Events = mpsc::Sender<Event>;

/// The event of a frame, or an error for a frame that has no business after the welcome.
pub(crate) fn event_of(frame: LiveToClient) -> Result<Event, ClientError> {
    match frame {
        LiveToClient::PipeOffer(o) => Ok(Event::PipeOffer(o)),
        LiveToClient::Query(q) => Ok(Event::Query(q)),
        LiveToClient::QuotaStatus(s) => Ok(Event::QuotaStatus(s)),
        LiveToClient::Error(e) => Ok(Event::Error(e.code)),
        LiveToClient::Challenge(_) | LiveToClient::Welcome(_) => Err(ClientError::Protocol),
    }
}

/// Token updates in frames of at most 1024 hashes each.
pub(crate) fn token_frames(add: &[Hash32], remove: &[Hash32]) -> Vec<TokenUpdate> {
    let n = add
        .len()
        .div_ceil(hashes_per_frame())
        .max(remove.len().div_ceil(hashes_per_frame()));
    (0..n)
        .map(|i| {
            let piece = |v: &[Hash32]| {
                v.chunks(hashes_per_frame())
                    .nth(i)
                    .unwrap_or_default()
                    .to_vec()
            };
            TokenUpdate {
                add: piece(add),
                remove: piece(remove),
                ..TokenUpdate::default()
            }
        })
        .collect()
}

/// How a connection ended.
enum Ended {
    Closed,
    Lost,
    /// It did not answer the ping of a nudge.
    Mute,
}

async fn command(opened: &mut Opened, cmd: Command) -> Result<bool, ClientError> {
    match cmd {
        Command::Close => return Ok(false),
        // `serve` and the tries look for themselves.
        Command::Look => {}
        Command::Tokens(u) => {
            for frame in token_frames(&u.add, &u.remove) {
                send_frame(&mut opened.ws, &LiveToRelay::Tokens(frame)).await?;
            }
        }
        Command::QueryReply(r) => {
            send_frame(&mut opened.ws, &LiveToRelay::QueryReply(r)).await?;
        }
    }
    Ok(true)
}

/// Events read from the socket and not yet in the app's channel, oldest first.
#[derive(Default)]
pub(crate) struct Backlog {
    events: VecDeque<Event>,
}

impl Backlog {
    /// An empty backlog.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    fn push(&mut self, event: Event) {
        self.events.push_back(event);
    }

    fn pop(&mut self) -> Option<Event> {
        self.events.pop_front()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub(crate) fn len(&self) -> usize {
        self.events.len()
    }

    fn is_full(&self) -> bool {
        self.len() >= MAX_BACKLOG
    }

    fn clear(&mut self) {
        self.events.clear();
    }
}

/// Queues the event of a frame behind the backlog. Every event but `QuotaStatus` waits its turn, so none
/// is lost or reordered. `QuotaStatus` is coalesced: the latest is always in `RelayClient::quota_status`,
/// so it is skipped when something is already waiting instead of making the app read stale quotas.
pub(crate) fn intake(
    core: &Core,
    events: &Events,
    backlog: &mut Backlog,
    frame: LiveToClient,
) -> Result<(), ClientError> {
    let event = event_of(frame)?;
    if let Event::QuotaStatus(s) = &event {
        *lock(&core.quota) = Some(s.clone());
        if backlog.is_empty() {
            _ = events.try_send(event);
        }
    } else {
        backlog.push(event);
    }
    Ok(())
}

/// Hands the oldest backlog event to the app once the channel has room.
pub(crate) async fn flush(events: &Events, backlog: &mut Backlog) {
    match events.reserve().await {
        Ok(permit) => {
            if let Some(event) = backlog.pop() {
                permit.send(event);
            }
        }
        Err(_) => backlog.clear(),
    }
}

async fn read_message(ws: &mut Ws, probe: &mut Probe) -> Result<Option<LiveToClient>, ClientError> {
    match tokio::time::timeout(IDLE, ws.next()).await {
        Err(_) | Ok(None | Some(Err(_) | Ok(Message::Close(_)))) => Err(ClientError::Transport),
        Ok(Some(Ok(Message::Binary(b)))) => decode(&b),
        Ok(Some(Ok(Message::Text(_)))) => Err(ClientError::Protocol),
        Ok(Some(Ok(message))) => {
            if matches!(message, Message::Pong(said) if said == PING) {
                probe.answered();
            }
            Ok(None)
        }
    }
}

async fn serve(
    core: &Core,
    mut opened: Opened,
    cmds: &mut mpsc::UnboundedReceiver<Command>,
    events: &Events,
    backlog: &mut Backlog,
) -> Ended {
    let mut probe = Probe::Idle(None);
    loop {
        if backlog.is_full() {
            return Ended::Lost;
        }
        let due = probe.due();
        tokio::select! {
            // All that waits in the socket is read before the ping is given up: its pong may be there. The app
            // takes its events first, or a burst of frames would fill the backlog.
            biased;
            () = flush(events, backlog), if !backlog.is_empty() => {}
            cmd = cmds.recv() => match cmd {
                None => return Ended::Closed,
                Some(Command::Look) => probe.look(),
                Some(c) => match command(&mut opened, c).await {
                    Ok(true) => {}
                    Ok(false) => return Ended::Closed,
                    Err(_) => return Ended::Lost,
                },
            },
            msg = read_message(&mut opened.ws, &mut probe) => match msg {
                Ok(Some(frame)) => {
                    if intake(core, events, backlog, frame).is_err() {
                        return Ended::Lost;
                    }
                }
                Ok(None) => {}
                Err(_) => return Ended::Lost,
            },
            () = due => {
                let ping = opened.ws.send(Message::Ping(PING.into()));
                if matches!(probe, Probe::Sent(_)) || !matches!(timeout(ANSWER, ping).await, Ok(Ok(()))) {
                    return Ended::Mute;
                }
                probe = Probe::Sent(Instant::now());
            }
        }
    }
}

/// Runs the first connection, then reconnects until closed. Without a first connection it tries at
/// once; every error of that try enters the reconnect loop, as after a cut. Only closing or dropping
/// the client ends it.
pub(crate) async fn run(
    core: Arc<Core>,
    first: Option<Opened>,
    mut cmds: mpsc::UnboundedReceiver<Command>,
    events: Events,
    stop: Arc<AtomicBool>,
) {
    let mut pace = Pace::new(core.config.reconnect_min, core.config.reconnect_max);
    let mut backlog = Backlog::new();
    let mut next = first;
    pace.at_once = next.is_none();
    while !stop.load(Ordering::Relaxed) {
        if next.is_none() {
            next = reconnect(&core, &stop, &mut pace, &mut cmds, &events, &mut backlog).await;
        }
        let Some(opened) = next.take() else { break };
        pace.connected();
        backlog.push(Event::Connected(opened.welcome.quota.clone()));
        let ended = serve(&core, opened, &mut cmds, &events, &mut backlog).await;
        if matches!(ended, Ended::Closed) {
            break;
        }
        pace.at_once = matches!(ended, Ended::Mute);
        core.connection.send_replace(ConnectionState::Connecting);
        backlog.push(Event::Disconnected);
    }
    core.connection.send_replace(ConnectionState::Down);
}

/// Waits and tries again until a connection opens; `None` once closed.
async fn reconnect(
    core: &Arc<Core>,
    stop: &Arc<AtomicBool>,
    pace: &mut Pace,
    cmds: &mut mpsc::UnboundedReceiver<Command>,
    events: &Events,
    backlog: &mut Backlog,
) -> Option<Opened> {
    loop {
        let mut waited = false;
        let wait = sleep_until(pace.next());
        tokio::pin!(wait);
        // Token changes made while disconnected are already in `core`; only `Close` and `Look` matter.
        // The backlog is drained before a new connection starts, so its events stay in order and the
        // connection does not read more while the app is stuck.
        loop {
            if waited && backlog.is_empty() {
                break;
            }
            tokio::select! {
                () = &mut wait, if !waited => waited = true,
                cmd = cmds.recv() => match cmd {
                    None | Some(Command::Close) => return None,
                    Some(Command::Look) if !waited => {
                        let sooner = wait.deadline().min(pace.look());
                        wait.as_mut().reset(sooner);
                    }
                    Some(_) => {}
                },
                () = flush(events, backlog), if !backlog.is_empty() => {}
            }
        }
        pace.trying();
        core.forget_connections();
        match attempt(core, stop, pace, cmds).await? {
            Ok(o) => return Some(o),
            // Also a proof of work that ran out of time: only `close` ends the client.
            Err(ClientError::Closed) if stop.load(Ordering::Relaxed) => return None,
            Err(error) => {
                pace.failed(&error);
                core.connection.send_replace(ConnectionState::Down);
            }
        }
    }
}

/// One try at a connection; `None` as soon as the client is closed or dropped, however long the relay
/// takes. Token changes made meanwhile may have missed the hello: they are sent after the welcome. After a
/// nudge, a try that hangs is left and the next one begins at once.
async fn attempt(
    core: &Arc<Core>,
    stop: &Arc<AtomicBool>,
    pace: &mut Pace,
    cmds: &mut mpsc::UnboundedReceiver<Command>,
) -> Option<Result<Opened, ClientError>> {
    let mut changed = Vec::new();
    let mut nudged = None;
    step(core);
    let mut opening = Box::pin(open(core, stop));
    let result = loop {
        tokio::select! {
            result = &mut opening => break result,
            () = hung(core, nudged.unwrap_or_else(Instant::now)), if nudged.is_some() => {
                pace.at_once = true;
                break Err(ClientError::Transport);
            }
            cmd = cmds.recv() => match cmd {
                None | Some(Command::Close) => return None,
                Some(Command::Look) => {
                    nudged = nudged.or_else(|| Some(Instant::now()));
                    pace.nudged = true;
                }
                Some(change @ Command::Tokens(_)) => changed.push(change),
                // A query of the connection that ended: its id means nothing on the next one.
                Some(Command::QueryReply(_)) => {}
            },
        }
    };
    let mut opened = match result {
        Ok(opened) => opened,
        Err(error) => return Some(Err(error)),
    };
    for change in changed {
        if let Err(error) = command(&mut opened, change).await {
            return Some(Err(error));
        }
    }
    Some(Ok(opened))
}
