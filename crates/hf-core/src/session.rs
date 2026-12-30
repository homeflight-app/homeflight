//! Runs one pairing session over the rendezvous channel: this side's `pair-msg`s out, the peer's in, the
//! confirmation emojis, the user's answer and the outcome (§9.4 to §9.7).

use std::time::Duration;

use hf_pairing::{Channel, Event, Outcome, PairingSession, Reason, Step};
use hf_proto::common::PublicKey;
use hf_proto::pairing::{PairMsg, PairRelayFrame};
use tokio::sync::oneshot;

use crate::api::PairingStep;
use crate::channel::{Ws, close, next, send};
use crate::error::Error;
use crate::names;
use crate::state::{Used, now};

/// How long what the peer said last is read for, once nothing can be sent to it.
const LAST_WORDS: Duration = Duration::from_secs(1);

/// What `Step::send_on` writes, flushed to the socket after the events of a step are shown.
#[derive(Default)]
struct Outbox(Vec<PairMsg>);

impl Channel for Outbox {
    fn send(&mut self, msg: &PairMsg) -> Result<(), hf_proto::Error> {
        self.0.push(msg.clone());
        Ok(())
    }
}

/// Drives the session from `step` to its outcome. Start with the step of
/// [`PairingSession::peer_joined`], called once the relay says the peer is in (§9.3 rule 3): neither the
/// channel's 10 minutes nor a step's 60 seconds start before that (§9.7). `show` gets the emojis, for a
/// `person` or an own device, when the user must answer. `ask` is called just before, with the identity of the peer, and the answer
/// comes on what it returns: nobody can give one earlier.
///
/// # Errors
/// `Pair` for a failed session; `Ws`; `Proto`.
pub async fn pump(
    mut ws: Ws,
    session: &mut PairingSession,
    mut used: Used,
    mut step: Step,
    person: bool,
    show: impl Fn(PairingStep) + Send,
    ask: impl Fn(Option<PublicKey>) -> oneshot::Receiver<bool> + Send,
) -> Result<Outcome, Error> {
    let mut emojis = [""; 4];
    let (mut asked, mut confirm) = (false, oneshot::channel().1);
    loop {
        let mut out = Outbox::default();
        let events = step.send_on(&mut out)?;
        if let Err(unsent) = send_all(&mut ws, &out.0).await {
            let reason = match failure(&events) {
                None => last_words(&mut ws, session, &mut used).await,
                own => own,
            };
            return Err(reason.map_or(unsent, Error::Pair));
        }
        for event in events {
            match event {
                Event::ShowEmojis(list) => emojis = list,
                Event::NeedConfirm { name, platform } => {
                    (asked, confirm) = (true, ask(session.peer()));
                    show(PairingStep::Emojis {
                        emojis: emojis.map(str::to_owned),
                        peer_name: names::shown(&name),
                        platform,
                        person,
                    });
                }
                // Whether it went well or not, the peer learns it from what was just sent. Awaited, not
                // spawned: `hf-cli` exits at once.
                Event::Done(outcome) => {
                    close(ws).await;
                    return Ok(*outcome);
                }
                Event::Failed(reason) => {
                    close(ws).await;
                    return Err(Error::Pair(reason));
                }
            }
        }
        step = tokio::select! {
            answer = &mut confirm, if asked => match answer {
                Ok(accepted) => {
                    asked = false;
                    session.confirm(accepted, now())
                }
                // Only a cancel drops the sender unused: that is not the user's no, so nothing is said to
                // the peer, which sees the channel close (§9.7). The task's abort takes effect here.
                Err(_) => std::future::pending().await,
            },
            next_step = wait(&mut ws, session, &mut used) => next_step?,
        };
    }
}

async fn send_all(ws: &mut Ws, msgs: &[PairMsg]) -> Result<(), Error> {
    for msg in msgs {
        send(ws, msg).await?;
    }
    Ok(())
}

fn failure(events: &[Event]) -> Option<Reason> {
    events.iter().find_map(|event| match event {
        Event::Failed(reason) => Some(*reason),
        _ => None,
    })
}

/// Why the peer ended the pairing, if it said so before it left: it declines and closes, and what this
/// side sends meanwhile fails before that is read.
async fn last_words(ws: &mut Ws, session: &mut PairingSession, used: &mut Used) -> Option<Reason> {
    let read = async {
        while let Ok(PairRelayFrame::Peer(bytes)) = next(ws).await {
            let step = session.handle(&PairMsg::decode(&bytes).ok()?, now(), used);
            if let Some(reason) = failure(&step.events) {
                return Some(reason);
            }
        }
        None
    };
    tokio::time::timeout(LAST_WORDS, read).await.ok()?
}

/// The next step: the peer's message, the relay saying the peer joined, the channel's end, or the step's
/// deadline (§9.7).
async fn wait(ws: &mut Ws, session: &mut PairingSession, used: &mut Used) -> Result<Step, Error> {
    let wait = Duration::from_secs(session.deadline().saturating_sub(now()));
    let frame = tokio::select! {
        frame = next(ws) => Some(frame?),
        () = tokio::time::sleep(wait) => None,
    };
    Ok(match frame {
        None => session.tick(now()),
        Some(PairRelayFrame::Peer(bytes)) => {
            let msg = PairMsg::decode(&bytes)?;
            session.handle(&msg, now(), used)
        }
        Some(PairRelayFrame::PeerJoined(_)) => session.peer_joined(now(), used),
        Some(PairRelayFrame::Allocated { .. }) => Step::default(),
        Some(PairRelayFrame::Closed { .. }) => session.closed(now()),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests;
