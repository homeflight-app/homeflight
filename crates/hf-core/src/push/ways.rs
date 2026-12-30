//! Which way carries a send to a sleeping phone (§8.8): direct if it connects, else a wake. The way
//! is picked before anything is sent, so a transfer under way is never cut.

use std::future::Future;
use std::pin::pin;
use std::time::Duration;

use tokio::time::{sleep, timeout};

use crate::api::Core;
use crate::peer::Peer;
use crate::pipe;
use crate::state::State;

/// The head start of the direct path: the phone is rung when it has not connected by then. Longer for one
/// heard on this local network, which is there and only has to answer.
const DIRECT_FIRST: Duration = Duration::from_millis(300);
#[cfg(feature = "iroh")]
const NEAR_FIRST: Duration = Duration::from_secs(2);
/// How long the direct path is tried in all. Less than the time a relay holds an object for a phone
/// it has just woken, so that the pipe still finds it (checked in `wake.rs`).
pub(super) const GIVE_UP: Duration = Duration::from_secs(10);
/// How often the relay is asked whether the phone that was rung has connected to it.
const LOOK: Duration = Duration::from_millis(250);
/// Its looks are this much further apart at most: a phone that wakes late is asked for less often.
const LOOK_MAX: Duration = Duration::from_secs(1);
/// How long the relay has to answer that.
const SHOWN: Duration = Duration::from_secs(1);

/// Waits for `connect` or for the phone to show at the relay, and sends nothing. Returns what `ring`
/// said, `None` when the direct path connected in time to ring nobody, and whether it connected.
/// `woke` tells whether the ring lets the pipe be used. `connect` has `head_start` before the ring.
pub(super) async fn first_way<R, F: Future<Output = bool>>(
    head_start: Duration,
    connect: impl Future<Output = bool>,
    ring: impl Future<Output = R>,
    woke: impl Fn(&R) -> bool,
    present: impl Fn() -> F,
) -> (Option<R>, bool) {
    let mut connect = pin!(connect);
    tokio::select! {
        up = &mut connect => {
            let said = if up { None } else { Some(ring.await) };
            return (said, up);
        }
        () = sleep(head_start) => {}
    }
    let mut ring = pin!(ring);
    let mut connected = None;
    let said = loop {
        tokio::select! {
            said = &mut ring => break said,
            up = &mut connect, if connected.is_none() => connected = Some(up),
        }
    };
    if let Some(up) = connected {
        return (Some(said), up);
    }
    if !woke(&said) {
        return (Some(said), connect.await);
    }
    let mut look = LOOK;
    loop {
        // One question at a time.
        let seen = async {
            sleep(look).await;
            present().await
        };
        tokio::select! {
            up = &mut connect => return (Some(said), up),
            seen = seen => if seen {
                return (Some(said), false);
            },
        }
        look = (look * 2).min(LOOK_MAX);
    }
}

impl Core {
    /// What the direct path to `peer` has before the phone is rung.
    #[cfg(feature = "iroh")]
    pub(super) async fn head_start(&self, state: &State, peer: &Peer) -> Duration {
        let links = self.inner.links.borrow().clone();
        let addr = crate::net::addr(state, &peer.node).ok();
        let heard = match (links.and_then(|links| links.iroh()), addr) {
            (Some(iroh), Some(addr)) => iroh.near().await.contains_key(&addr.id),
            _ => false,
        };
        if heard { NEAR_FIRST } else { DIRECT_FIRST }
    }

    #[cfg(not(feature = "iroh"))]
    #[allow(clippy::unused_async)]
    pub(super) async fn head_start(&self, _state: &State, _peer: &Peer) -> Duration {
        DIRECT_FIRST
    }

    /// Whether the direct path to `peer` connects within [`GIVE_UP`]; the connection is kept for the
    /// push.
    #[cfg(feature = "iroh")]
    pub(crate) async fn connect_direct(&self, state: &State, peer: &Peer) -> bool {
        use crate::service::links::Wire;

        let attempt = async {
            let links = Wire::Service(self.inner.links.subscribe()).links().await;
            let addr = crate::net::addr(state, &peer.node).ok()?;
            links.ok()?.iroh()?.connect(&addr).await.ok()
        };
        timeout(GIVE_UP, attempt).await.ok().flatten().is_some()
    }

    /// A build without iroh has no direct path: the phone is rung at once.
    #[cfg(not(feature = "iroh"))]
    #[allow(clippy::unused_async)]
    pub(crate) async fn connect_direct(&self, _state: &State, _peer: &Peer) -> bool {
        false
    }

    /// Whether the relay says that `peer` is connected; no answer is "not seen".
    pub(crate) async fn shows(&self, state: &State, peer: &Peer) -> bool {
        let target = pipe::target(state, &peer.prekey.identity, peer.token);
        let links = self.inner.links.borrow().clone();
        let relay = target.ok().and_then(|to| Some((links?.pipe_to(&to)?, to)));
        let Some((relay, to)) = relay else {
            return false;
        };
        let asked = relay.presence(&to.mailbox, &to.token);
        matches!(timeout(SHOWN, asked).await, Ok(Ok(Some(_))))
    }
}

#[cfg(test)]
mod tests;
