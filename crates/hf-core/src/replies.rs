//! `receive`'s side of the answers: the task that sends an `ack` or a `chunk-retry` back.

use std::collections::HashMap;
use std::pin::pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hf_proto::common::{Hash32, Id16, PublicKey, Verified};
#[cfg(feature = "iroh")]
use hf_proto::envelope::chunk::ObjectHeader;
use hf_proto::identity::prekey::Prekey;
use hf_transport_relay::RelayClient;
use tokio::sync::mpsc::UnboundedSender;
use tokio::task::JoinHandle;

use crate::control::{self, Reply};
use crate::error::Error;
use crate::guardian::persons;
#[cfg(feature = "iroh")]
use crate::net;
use crate::peer;
use crate::pipe;
use crate::renew;
use crate::service::foreign::Foreign;
use crate::state::{self, State};

mod received;

pub use received::{Finished, Received};
pub(crate) use received::{kept, write};

/// What [`Replier::new`] takes for the direct path.
pub use crate::service::links::Endpoint;

/// The longest try of an answer by iroh.
const IROH_WAIT: Duration = Duration::from_secs(5);

/// How long an `ack` has one way to itself before it goes by the other too.
const ACK_ALONE: Duration = Duration::from_secs(1);

/// The longest try by the pipe: the sender takes the object only between its own.
const PIPE_WAIT: Duration = Duration::from_secs(30);

/// The most answers on their way at once.
const TURNS: usize = 16;

/// The most answers that wait for a turn or have one. Whoever misses one beyond asks again.
const WAITING: usize = 512;

/// An answer waiting to be sent.
pub struct Answer {
    /// The identity of the transfer's sender.
    pub to: PublicKey,
    /// Whether the object it answers came by the relay pipe.
    pub pipe: bool,
    /// The answer itself.
    pub reply: Reply,
}

#[cfg(all(test, feature = "iroh"))]
#[allow(clippy::unwrap_used)]
mod turns_tests;

/// Sends answers over the ways `receive` listens on.
#[derive(Clone)]
pub struct Replier {
    state: Arc<State>,
    direct: Endpoint,
    pipe: Option<Arc<RelayClient>>,
    /// The senders to the relays of peers that are not on this device's.
    foreign: Arc<Foreign>,
    permits: Arc<tokio::sync::Semaphore>,
    waiting: Arc<tokio::sync::Semaphore>,
    /// The turns of the `ack`s to guardians: one that is away holds none of `permits`.
    aside: Arc<tokio::sync::Semaphore>,
    /// Fresh prekeys fetched by card query, in memory only, by peer identity.
    prekeys: Arc<Mutex<HashMap<PublicKey, Verified<Prekey>>>>,
    /// Where a diagnostic that a send could not answer goes.
    messages: UnboundedSender<String>,
    /// The relation the answers are about, for a peer that is in more than one.
    of: Option<String>,
}

impl Replier {
    /// Answers sent over the ways `receive` listens on.
    #[must_use]
    pub fn new(
        state: State,
        direct: Endpoint,
        pipe: Option<Arc<RelayClient>>,
        messages: UnboundedSender<String>,
    ) -> Self {
        Self {
            foreign: Arc::new(Foreign::new(&state)),
            state: Arc::new(state),
            direct,
            pipe,
            permits: Arc::new(tokio::sync::Semaphore::new(TURNS)),
            waiting: Arc::new(tokio::sync::Semaphore::new(WAITING)),
            aside: Arc::new(tokio::sync::Semaphore::new(TURNS)),
            prekeys: Arc::new(Mutex::new(HashMap::new())),
            messages,
            of: None,
        }
    }

    /// This replier, for answers about the relation `of` ([`persons::find`]).
    pub(crate) fn about(&self, of: String) -> Self {
        let of = Some(of);
        Self { of, ..self.clone() }
    }

    /// Sends each answer in its own task, which waits for its turn; one that cannot be sent is dropped.
    #[must_use]
    pub fn post(&self, answers: Vec<Answer>) -> Vec<JoinHandle<()>> {
        self.spawn(&self.permits, answers)
    }

    /// Whether every answer posted has left, or was given up; those to guardians aside.
    pub(crate) fn idle(&self) -> bool {
        self.permits.available_permits() == TURNS
    }

    /// [`Replier::post`] for the guardians, in turns of their own.
    pub(crate) fn post_aside(&self, answers: Vec<Answer>) -> Vec<JoinHandle<()>> {
        self.spawn(&self.aside, answers)
    }

    fn spawn(
        &self,
        turns: &Arc<tokio::sync::Semaphore>,
        answers: Vec<Answer>,
    ) -> Vec<JoinHandle<()>> {
        answers
            .into_iter()
            .filter_map(|answer| {
                let place = Arc::clone(&self.waiting).try_acquire_owned().ok()?;
                let (replier, turns) = (self.clone(), Arc::clone(turns));
                let free = Arc::clone(&turns).try_acquire_owned().ok();
                Some(tokio::spawn(async move {
                    let turn = match free {
                        Some(turn) => turn,
                        None => match turns.acquire_owned().await {
                            Ok(turn) => turn,
                            Err(_) => return,
                        },
                    };
                    replier.deliver(answer).await;
                    drop((turn, place));
                }))
            })
            .collect()
    }

    /// By the way the object came, and by the other if that fails; whether it went.
    pub(crate) async fn deliver(&self, answer: Answer) -> bool {
        self.deliver_noting(answer, |_, _| {}).await
    }

    /// A line for whoever runs `receive`.
    pub(crate) fn note(&self, line: &str) {
        let _ = self.messages.send(line.to_owned());
    }

    /// [`Replier::deliver`], telling `note` the envelope's id and manifest hash before it leaves.
    pub(crate) async fn deliver_noting(
        &self,
        answer: Answer,
        note: impl FnOnce(Id16, Hash32) + Send,
    ) -> bool {
        let now = state::now();
        let (to, of) = (hex::encode(answer.to), self.of.as_deref());
        let Ok(peer) = persons::find(&self.state, &to, of, now) else {
            return false;
        };
        let name = peer.name.clone();
        let Ok(peer) = self.with_fresh_prekey(peer, now).await else {
            let _ = self.messages.send(format!(
                "cannot answer {name}: its prekey is too old and it does not answer"
            ));
            return false;
        };
        let sealed = control::seal_hashed(&self.state, &peer, &answer.reply, now);
        let Ok((envelope, hash, head)) = sealed else {
            return false;
        };
        note(envelope, hash);
        let mut first = pin!(self.by(answer.pipe, &peer, envelope, head.clone()));
        // Two of an `ack` count as one; two of anything else may count twice.
        if matches!(answer.reply, Reply::Ack { .. }) {
            tokio::select! {
                sent = &mut first => if sent {
                    return true;
                },
                () = tokio::time::sleep(ACK_ALONE) => {
                    let mut second = pin!(self.by(!answer.pipe, &peer, envelope, head));
                    return tokio::select! {
                        sent = &mut first => sent || second.await,
                        sent = &mut second => sent || first.await,
                    };
                }
            }
        } else if first.await {
            return true;
        }
        self.by(!answer.pipe, &peer, envelope, head).await
    }

    /// One try by the pipe or by iroh; whether it went.
    async fn by(&self, pipe: bool, peer: &peer::Peer, envelope: Id16, head: Vec<u8>) -> bool {
        let sent = if pipe {
            tokio::time::timeout(PIPE_WAIT, self.by_pipe(peer, envelope, head)).await
        } else {
            tokio::time::timeout(IROH_WAIT, self.by_iroh(peer, envelope, head)).await
        };
        matches!(sent, Ok(Ok(())))
    }

    /// `peer` with a prekey fresh enough to seal an answer now, from the cache, the peer or a card query.
    async fn with_fresh_prekey(&self, mut peer: peer::Peer, now: u64) -> Result<peer::Peer, Error> {
        let target = pipe::target(&self.state, &peer.prekey.identity, peer.token)?;
        let stored = self.cached_prekey(&peer.prekey);
        let to = self.foreign.pipe_to(self.pipe.as_ref(), &target);
        let relay = renew::fresh_prekey(&peer.name, &target, &stored, to.as_ref(), now);
        let direct = Some(&self.direct);
        let fresh = renew::renewed(direct, &self.state, &peer, &stored, now, relay).await?;
        if fresh.created > peer.prekey.created
            && let Ok(mut cache) = self.prekeys.lock()
        {
            cache.insert(peer.prekey.identity, fresh.clone());
        }
        peer.prekey = fresh;
        Ok(peer)
    }

    /// The cached prekey of this device when newer than `current`.
    fn cached_prekey(&self, current: &Verified<Prekey>) -> Verified<Prekey> {
        self.prekeys
            .lock()
            .ok()
            .and_then(|cache| cache.get(&current.identity).cloned())
            .filter(|cached| cached.created > current.created)
            .unwrap_or_else(|| current.clone())
    }

    async fn by_iroh(&self, peer: &peer::Peer, tid: Id16, head: Vec<u8>) -> Result<(), Error> {
        push_head(&self.direct, &self.state, peer, tid, head).await
    }

    async fn by_pipe(&self, peer: &peer::Peer, tid: Id16, head: Vec<u8>) -> Result<(), Error> {
        let target = pipe::target(&self.state, &peer.prekey.identity, peer.token)?;
        let to = self.foreign.pipe_to(self.pipe.as_ref(), &target);
        let to = to.ok_or(Error::Relay(hf_transport_relay::ClientError::Closed))?;
        let length = head.len() as u64;
        let body = std::io::Cursor::new(head);
        to.send_object(&target.mailbox, &tid, 0, &target.token, length, body)
            .await?;
        Ok(())
    }
}

/// Pushes an answer's one object to `peer` by the direct path.
#[cfg(feature = "iroh")]
async fn push_head(
    direct: &Endpoint,
    state: &State,
    peer: &peer::Peer,
    tid: Id16,
    head: Vec<u8>,
) -> Result<(), Error> {
    let header = ObjectHeader {
        transfer_id: tid,
        n: 0,
        length: head.len() as u64,
        ..ObjectHeader::default()
    };
    let addr = net::addr(state, &peer.node)?;
    direct
        .send_object(addr, &header, std::io::Cursor::new(head))
        .await
        .map_err(|e| Error::Iroh(e.to_string()))?;
    Ok(())
}

#[cfg(not(feature = "iroh"))]
#[allow(clippy::unused_async)]
async fn push_head(
    _direct: &Endpoint,
    _state: &State,
    _peer: &peer::Peer,
    _tid: Id16,
    _head: Vec<u8>,
) -> Result<(), Error> {
    Err(Error::Iroh("no endpoint".into()))
}
