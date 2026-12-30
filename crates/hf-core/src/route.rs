//! Routing a transfer's objects: iroh, the relay pipe, or `auto`, retrying cuts from some objects back.

use std::collections::VecDeque;
use std::time::Duration;

use hf_delivery::{Block, SendState, WaitReason};
use hf_proto::common::Id16;
use tokio::time::Instant;

use crate::control::{self, Asked, Verdict, Watch};
use crate::error::Error;
use crate::links::{self, Link, NoLink, RelayPipe, Replies};
use crate::outgoing::Spool;
use crate::peer;
use crate::pipe;
use crate::report::Report;
use crate::send::Via;
use crate::service::links::Wire;
use crate::service::queue::ack_wait;
use crate::state::{self, State};

mod clock;
mod errors;
mod put;

use clock::Clock;
use errors::{both, give_up, quota, retryable, unconfirmed};
use put::positions;

/// The wait for the receiver's answer after the last object.
const ACK_WAIT: Duration = Duration::from_mins(1);
/// How long a head sent again waits for an answer before the last chunk follows it.
const PROBE_WAIT: Duration = Duration::from_secs(5);
const WAITING: SendState = SendState::Waiting(WaitReason::Confirmation);
const NO_DIRECT: &str = "this build has no direct path";
const UNCONFIRMED: &str = "sent, but the recipient did not confirm it arrived";
const BACKOFF_START: Duration = Duration::from_secs(1);
const BACKOFF_MAX: Duration = Duration::from_secs(30);
const FALLBACK_LINE: &str = "the direct path failed: continuing through the relay mailbox";
/// The path the last object took, and how to say it.
#[derive(Debug, Clone, Copy)]
pub struct Route {
    /// `direct` or `relay`, as the JSON result names it.
    pub name: &'static str,
    /// For people, in English.
    pub text: &'static str,
}
pub(crate) const fn route(name: &'static str, text: &'static str) -> Route {
    Route { name, text }
}
/// The relay's pipe, named `relay` for its last object.
pub(crate) const RELAY_ROUTE: Route = route("relay", "through the relay mailbox");
/// How long a send insists, and for what.
#[derive(Debug, Clone, Copy)]
pub struct Patience {
    /// Give up after this long without a new object or an answer.
    pub retry_for: Duration,
}
/// What a send holds for its whole run: how long it insists, where its connections come from and the
/// answers heard on them.
pub(crate) struct SendPlan {
    pub(crate) patience: Patience,
    pub(crate) wire: Wire,
    pub(crate) replies: tokio::sync::broadcast::Receiver<Vec<u8>>,
}

/// Pushes the head and every chunk of `spool` by the way `via` says, retrying failures of every way. It
/// returns only once the receiver's `ack` arrived.
///
/// # Errors
/// `Declined` and `Blocked` when the receiver refuses it or cannot take it; `Usage` for a missing relay or
/// mailbox, or a chunk asked for too often; `Iroh` when a way fails for good
/// or no `ack` arrives, with the resume command.
pub(crate) async fn push_transfer(
    via: &Via,
    state: &State,
    peer: &peer::Peer,
    transfer: Id16,
    spool: &mut Spool,
    report: &dyn Report,
    plan: SendPlan,
) -> Result<Route, Error> {
    let SendPlan {
        patience: Patience { retry_for },
        wire,
        replies,
    } = plan;
    let watch = Some(watch(state, peer, transfer, spool, retry_for)?);
    let moved = spool.moved().clone();
    let mut clock = tokio::time::Instant::now();
    let retrier = Retrier {
        watch,
        spool,
        clock: &mut clock,
        retry_for,
        transfer,
    };
    let replies = Replies::new(replies);
    let direct = || {
        let (wire, replies) = (wire.clone(), replies.clone());
        links::direct(
            state,
            peer,
            transfer,
            wire,
            replies,
            moved.clone(),
            retry_for,
        )
    };
    let pipe = |target| {
        let (wire, replies) = (wire.clone(), replies.clone());
        RelayPipe::new(target, transfer, wire, replies, moved.clone())
    };
    match via {
        Via::Direct => match direct() {
            Some(link) => retrier.run(Some(link), None::<NoLink>, || {}).await,
            None => Err(Error::Iroh(NO_DIRECT.into())),
        },
        Via::Relay => {
            let target = pipe::target(state, &peer.prekey.identity, peer.token)?;
            retrier.run(None::<NoLink>, Some(pipe(target)), || {}).await
        }
        Via::Auto => {
            let pipe = auto_pipe(state, peer).map(pipe);
            retrier
                .run(direct(), pipe, || report.say(FALLBACK_LINE))
                .await
        }
    }
}

/// What the sender expects back: an answer from `peer` about the manifest it was sent.
fn watch<'a>(
    state: &'a State,
    peer: &peer::Peer,
    transfer: Id16,
    spool: &Spool,
    retry_for: Duration,
) -> Result<Watch<'a>, Error> {
    // A guardian cannot see the manifest of what it holds.
    let manifest_hash = spool.manifest_hash();
    if manifest_hash.is_none() && !spool.is_hold() {
        let why = "this send was stored without what is needed to confirm it: send it again";
        return Err(Error::Usage(why.into()));
    }
    let ack = ack_wait().unwrap_or(ACK_WAIT);
    let wait = if retry_for.is_zero() {
        ack
    } else {
        ack.min(retry_for)
    };
    Ok(Watch {
        peer: peer.prekey.identity,
        transfer,
        manifest_hash,
        chunks: spool.len() as u64,
        wait,
        asked: Asked::default(),
        open: Box::new(move |bytes| control::open(state, bytes, state::now()).ok()),
    })
}
fn auto_pipe(state: &State, peer: &peer::Peer) -> Option<pipe::Target> {
    state.relay.as_ref()?;
    pipe::target(state, &peer.prekey.identity, peer.token).ok()
}
struct Retrier<'a, C> {
    /// `None` when the transport taking the last object is the end of it.
    watch: Option<Watch<'a>>,
    spool: &'a mut Spool,
    clock: &'a mut C,
    retry_for: Duration,
    transfer: Id16,
}

impl<C: Clock> Retrier<'_, C> {
    async fn run<D: Link, P: Link>(
        self,
        mut direct: Option<D>,
        mut pipe: Option<P>,
        mut fell_back: impl FnMut(),
    ) -> Result<Route, Error> {
        let Retrier {
            mut watch,
            spool,
            clock,
            retry_for,
            transfer,
        } = self;
        let mut last = clock.now();
        let mut wait = BACKOFF_START;
        let result = loop {
            if let Some(link) = direct.as_mut() {
                link.restart().await;
            }
            if let Some(link) = pipe.as_mut() {
                link.restart().await;
            }
            let outcome = {
                let mut progress = || {
                    last = clock.now();
                    wait = BACKOFF_START;
                };
                let round = Round {
                    spool: &mut *spool,
                    watch: &mut watch,
                    progress: &mut progress,
                    tid: transfer,
                };
                round.run(&mut direct, &mut pipe, &mut fell_back).await
            };
            match outcome {
                Ok(Some(route)) => break Ok(route),
                Ok(None) => break Err(Error::Iroh("no objects to send".into())),
                Err(error) if !retryable(&error) => break Err(error),
                Err(error) => {
                    let elapsed = clock.now().saturating_sub(last);
                    if retry_for.is_zero() || elapsed >= retry_for {
                        break Err(give_up(unconfirmed(error, spool, watch.as_ref()), transfer));
                    }
                    let remaining = retry_for.saturating_sub(elapsed);
                    let nap = wait.min(remaining);
                    clock.wait(nap).await;
                    if nap >= remaining {
                        break Err(give_up(unconfirmed(error, spool, watch.as_ref()), transfer));
                    }
                    wait = (wait * 2).min(BACKOFF_MAX);
                }
            }
        };
        if let Some(link) = direct.as_mut() {
            link.restart().await;
        }
        if let Some(link) = pipe.as_mut() {
            link.restart().await;
        }
        result
    }
}
/// One pass over the ways, sharing the transfer, its answers and the progress note.
struct Round<'r, 'w, F> {
    spool: &'r mut Spool,
    watch: &'r mut Option<Watch<'w>>,
    progress: &'r mut F,
    tid: Id16,
}

/// How a way ended a pass that did not fail.
enum Sent {
    /// Confirmed, or nothing to confirm.
    Done(Option<Route>),
    /// Every object went out and no `ack` came back.
    Unconfirmed,
}

impl<F: FnMut()> Round<'_, '_, F> {
    async fn run<D: Link, P: Link>(
        mut self,
        direct: &mut Option<D>,
        pipe: &mut Option<P>,
        fell_back: &mut impl FnMut(),
    ) -> Result<Option<Route>, Error> {
        let total = 1 + self.spool.len() as u64;
        let mut route = None;
        let mut direct_err = None;
        if let Some(link) = direct.as_mut() {
            let mut start = self.spool.delivered();
            let mut sent = self.send_range(link, positions(self.spool, true)).await;
            // Cut on its way, not unreachable: a receiver that started again is there in a moment, and the
            // pipe would take all the rest. One that takes nothing new before the next cut goes by the pipe.
            while pipe.is_some()
                && self.spool.delivered() > start
                && matches!(&sent, Err(error) if retryable(error))
            {
                start = self.spool.delivered();
                link.restart().await;
                sent = self.send_range(link, positions(self.spool, true)).await;
            }
            match sent {
                Ok(Sent::Unconfirmed) => return Err(Error::Iroh(UNCONFIRMED.into())),
                Ok(Sent::Done(sent)) => {
                    route = sent;
                    if self.spool.delivered() >= total {
                        return Ok(route);
                    }
                }
                Err(error) if retryable(&error) => direct_err = Some(error),
                Err(error) => return Err(error),
            }
        }
        let fallback = direct_err.is_some();
        if let Some(link) = pipe.as_mut() {
            if fallback {
                fell_back();
            }
            let start = self.spool.delivered();
            // With everything sent, only the head makes the receiver answer again.
            let found = positions(self.spool, !fallback || start >= total);
            match self.send_range(link, found).await {
                Ok(Sent::Unconfirmed) => return Err(Error::Iroh(UNCONFIRMED.into())),
                Ok(Sent::Done(sent)) => route = sent.or(route),
                Err(relay) if !retryable(&relay) => return Err(relay),
                Err(relay) => {
                    let error = match direct_err {
                        Some(iroh) => both(&iroh, &relay),
                        None => relay,
                    };
                    return Err(error);
                }
            }
        } else if let Some(iroh) = direct_err {
            return Err(iroh);
        }
        Ok(route)
    }

    /// Sends `positions`, hearing the receiver between objects and after the last one.
    async fn send_range<L: Link>(
        &mut self,
        link: &mut L,
        positions: impl IntoIterator<Item = u64>,
    ) -> Result<Sent, Error> {
        let total = 1 + self.spool.len() as u64;
        let mut queue: VecDeque<u64> = positions.into_iter().collect();
        let mut route = None;
        // All was taken and no `ack` came. A receiver that lost the rest with its round says nothing to a
        // head, so the last chunk follows one that stays unanswered: usually only the `ack` was lost.
        let mut rest = (total > 1 && self.spool.delivered() >= total).then(|| total - 1);
        loop {
            let (verdict, idle) = match queue.pop_front() {
                Some(pos) => {
                    let (n, bytes) = self.spool.object_at(pos)?;
                    let sent = self.put(link, pos, n, bytes).await;
                    route = Some(sent.map_err(|e| quota(e, self.tid))?);
                    if let Some(watch) = self.watch.as_mut() {
                        watch.asked.put(n);
                    }
                    if self.spool.note(pos)? {
                        (self.progress)();
                        self.spool.tell_progress();
                    }
                    (self.hear(link, Duration::ZERO).await?, false)
                }
                None if self.watch.is_none() => return Ok(Sent::Done(route)),
                None => match rest.take() {
                    None => (self.hear_asking(link).await?, true),
                    Some(pos) => match self.hear(link, PROBE_WAIT).await? {
                        Verdict::Ignored => {
                            queue.push_back(pos);
                            continue;
                        }
                        verdict => (verdict, false),
                    },
                },
            };
            match verdict {
                Verdict::Confirmed => return Ok(Sent::Done(route)),
                Verdict::Declined(reason) => return Err(Error::Declined(reason)),
                Verdict::Unsupported => return Err(Error::Blocked(Block::UpdateNeeded)),
                Verdict::Rewind(from) if from < queue.front().copied().unwrap_or(total) => {
                    queue = (from..total).collect();
                    rest = None;
                    let broke = self.watch.as_ref().is_some_and(|w| w.asked.broke);
                    self.spool.tell_again(broke);
                }
                _ if idle => return Ok(Sent::Unconfirmed),
                _ => {}
            }
        }
    }

    /// The first answer that counts: among those already here, or within `limit` and the watch's wait.
    async fn hear<L: Link>(&mut self, link: &mut L, limit: Duration) -> Result<Verdict, Error> {
        let Some(watch) = self.watch.as_mut() else {
            return Ok(Verdict::Ignored);
        };
        self.spool.tell_if(!limit.is_zero(), WAITING);
        let deadline = Instant::now() + limit.min(watch.wait);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let Some(bytes) = link.reply(left).await else {
                return Ok(Verdict::Ignored);
            };
            let verdict = watch.read(&bytes);
            let verdict = verdict.inspect_err(|_| self.spool.tell_damaged())?;
            if verdict != Verdict::Ignored {
                return Ok(verdict);
            }
        }
    }
}
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
#[path = "route_tests.rs"]
mod tests;
