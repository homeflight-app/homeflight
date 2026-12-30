//! With no relay connected, a desktop dials the paired devices it hears on the local network and keeps the
//! connection. Its firewall may refuse what nobody asked for (Windows, until an administrator says
//! otherwise): then nobody can dial it, but what it dials serves both ways.

use std::collections::HashMap;
use std::hash::Hash;
use std::time::Duration;

use hf_transport_relay::ConnectionState;
use iroh::{EndpointAddr, EndpointId};
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio::time::{Instant, interval_at, timeout};

use crate::api::Core;
use crate::net;
use crate::push::registration::mobile;
use crate::service::links::{Endpoint, Links};
use crate::state::Store;

/// How often it looks at who is heard, and the first wait before a peer is dialled again.
const EVERY: Duration = Duration::from_secs(2);
/// The longest wait before a peer that is heard and does not answer is dialled again.
const LONGEST: Duration = Duration::from_mins(1);
/// The longest one dial.
const DIAL: Duration = Duration::from_secs(10);

impl Core {
    /// Runs `work`, and beside it the dials of a desktop, which end with it. A phone dials nobody: no
    /// firewall of its own keeps the others out, and an open connection costs it battery.
    pub(crate) async fn dialling<T>(&self, links: &Links, work: impl Future<Output = T>) -> T {
        let Some(iroh) = links.iroh() else {
            return work.await;
        };
        if mobile(self.inner.options.platform as u64) {
            return work.await;
        }
        let relay = links.relay().map(|relay| relay.connection());
        let heard = || iroh.near();
        let dial = |node| self.clone().dial(iroh.clone(), node);
        tokio::select! {
            done = work => done,
            () = keep(relay, heard, dial) => std::future::pending().await,
        }
    }

    /// Whether it connected.
    async fn dial(self, iroh: Endpoint, node: EndpointId) -> bool {
        // Read now: it may have been removed since the round started.
        let state = self.inner.store.load();
        state.is_ok_and(|state| net::paired(&state, &node))
            && iroh.connect(&EndpointAddr::new(node)).await.is_ok()
    }
}

/// Dials who is `heard`, while `relay` is not connected. Never ends.
async fn keep<P, S, H, D>(
    relay: Option<watch::Receiver<ConnectionState>>,
    heard: impl Fn() -> H,
    dial: impl Fn(P) -> D,
) where
    P: Clone + Eq + Hash + Send + 'static,
    S: PartialEq,
    H: Future<Output = HashMap<P, S>>,
    D: Future<Output = bool> + Send + 'static,
{
    let mut tries = Tries(HashMap::new());
    loop {
        relay_is(relay.clone(), false).await;
        tokio::select! {
            biased;
            () = relay_is(relay.clone(), true) => tries.cut(Instant::now()),
            () = look(&mut tries, &heard, &dial) => {}
        }
    }
}

/// Waits until `relay` is `connected`, or is not.
async fn relay_is(relay: Option<watch::Receiver<ConnectionState>>, connected: bool) {
    let is = match relay {
        Some(mut relay) => {
            let is = |state: &ConnectionState| (*state == ConnectionState::Up) == connected;
            relay.wait_for(is).await.is_ok()
        }
        None => !connected,
    };
    if !is {
        std::future::pending::<()>().await;
    }
}

/// One dial at a time to each peer; dropped, it cuts them. Never ends.
async fn look<P, S, H, D>(tries: &mut Tries<P, S>, heard: impl Fn() -> H, dial: impl Fn(P) -> D)
where
    P: Clone + Eq + Hash + Send + 'static,
    S: PartialEq,
    H: Future<Output = HashMap<P, S>>,
    D: Future<Output = bool> + Send + 'static,
{
    let mut dials = JoinSet::new();
    let mut every = interval_at(Instant::now() + EVERY, EVERY);
    loop {
        tokio::select! {
            Some(ended) = dials.join_next() => {
                match ended {
                    // Only the peer itself can do that: once it leaves, it is a new one.
                    Ok((peer, true)) => drop(tries.0.remove(&peer)),
                    Ok((peer, false)) => tries.failed(&peer, Instant::now()),
                    Err(_) => {}
                }
            }
            _ = every.tick() => {
                for peer in tries.due(heard().await, Instant::now()) {
                    let dialled = timeout(DIAL, dial(peer.clone()));
                    dials.spawn(async move {
                        (peer, dialled.await.unwrap_or(false))
                    });
                }
            }
        }
    }
}

/// The dials to one peer.
struct Try<S> {
    heard: S,
    dialling: bool,
    /// Not again before.
    at: Instant,
    wait: Duration,
}

struct Tries<P, S>(HashMap<P, Try<S>>);

impl<P: Clone + Eq + Hash, S: PartialEq> Tries<P, S> {
    /// Who of `near`, heard and not connected, is dialled `now`. One heard on another network starts over
    /// from the short wait, and so does one that was away for long: anyone can say in its name that it left.
    fn due(&mut self, near: HashMap<P, S>, now: Instant) -> Vec<P> {
        self.0
            .retain(|p, t| t.dialling || near.contains_key(p) || now < t.at + LONGEST);
        let mut due = Vec::new();
        for (peer, heard) in near {
            let known = self.0.get(&peer);
            let dialling = known.is_some_and(|t| t.dialling);
            if known.is_none_or(|t| t.heard != heard) {
                let new = Try {
                    heard,
                    dialling,
                    at: now,
                    wait: EVERY,
                };
                self.0.insert(peer.clone(), new);
            }
            if let Some(t) = self.0.get_mut(&peer).filter(|t| !t.dialling && t.at <= now) {
                t.dialling = true;
                due.push(peer);
            }
        }
        due
    }

    /// The dial to `peer` failed.
    fn failed(&mut self, peer: &P, now: Instant) {
        if let Some(t) = self.0.get_mut(peer) {
            t.dialling = false;
            t.at = now + t.wait;
            t.wait = (t.wait * 2).min(LONGEST);
        }
    }

    /// The dials under way were cut.
    fn cut(&mut self, now: Instant) {
        let under_way: Vec<P> = self
            .0
            .iter()
            .filter(|(_, t)| t.dialling)
            .map(|(p, _)| p.clone())
            .collect();
        for peer in under_way {
            self.failed(&peer, now);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
