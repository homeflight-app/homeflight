//! What is known of the peers on the local network, whoever told us: `lan.rs` or the app (`told.rs`).

use std::collections::{BTreeSet, HashMap};
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use iroh::EndpointId;
use iroh::address_lookup::{EndpointData, EndpointInfo, Error, Item};
use n0_future::boxed::BoxStream;
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::Allow;
use crate::transport::IrohTransport;

pub(crate) const RESOLVE_FOR: Duration = Duration::from_secs(10);
pub(crate) const MAX_PEERS: usize = 256;
pub(crate) const MAX_ADDRS: usize = 16;

pub(crate) type Addrs = BTreeSet<SocketAddr>;

#[derive(Debug, Default)]
pub(crate) struct Peers {
    pub(crate) known: HashMap<EndpointId, Addrs>,
    pub(crate) waiting: Vec<(EndpointId, mpsc::Sender<Addrs>)>,
    /// A peer was turned away: `swarm-discovery` keeps its own unbounded list, emptied only by a restart.
    pub(crate) crowded: bool,
    /// How many times `known` was emptied, as when the network changes.
    pub(crate) emptied: u64,
}

/// When a peer was heard: another value once the network changed, not when only what the peer announces does,
/// which anyone on the network can say in its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heard(u64);

#[derive(Debug)]
pub(crate) struct Shared {
    pub(crate) me: EndpointId,
    /// Who takes a place in the table.
    pub(crate) allow: Allow,
    /// What we announce.
    pub(crate) own: Mutex<Addrs>,
    peers: Mutex<Peers>,
}

impl Shared {
    /// Anyone takes a place: `Told`, whose caller has already chosen, and tests.
    pub(crate) fn new(me: EndpointId) -> Self {
        Self::only(me, Allow(Arc::new(|_| true)))
    }

    pub(crate) fn only(me: EndpointId, allow: Allow) -> Self {
        Shared {
            me,
            allow,
            own: Mutex::default(),
            peers: Mutex::default(),
        }
    }

    pub(crate) fn peers(&self) -> MutexGuard<'_, Peers> {
        self.peers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes in what a peer announced, none of it trusted. No address means it is gone.
    pub(crate) fn heard(&self, id: &str, addrs: &[(IpAddr, u16)]) {
        let Ok(id) = id.parse::<EndpointId>() else {
            return;
        };
        if id == self.me || !(self.allow.0)(&id) {
            return;
        }
        let addrs: Addrs = addrs
            .iter()
            .filter(|(ip, port)| *port != 0 && !ip.is_unspecified() && !ip.is_multicast())
            .map(|(ip, port)| SocketAddr::new(*ip, *port))
            .take(MAX_ADDRS)
            .collect();
        let mut peers = self.peers();
        if addrs.is_empty() {
            peers.known.remove(&id);
            return;
        }
        if peers.known.get(&id) == Some(&addrs) {
            return;
        }
        peers.waiting.retain(|(_, tx)| !tx.is_closed());
        if !peers.known.contains_key(&id) && peers.known.len() >= MAX_PEERS {
            peers.crowded = true;
            let wanted = peers.waiting.iter().any(|(w, _)| *w == id);
            let Some(other) = peers.known.keys().next().copied().filter(|_| wanted) else {
                return;
            };
            peers.known.remove(&other);
        }
        for (_, tx) in peers.waiting.iter().filter(|(w, _)| *w == id) {
            let _ = tx.try_send(addrs.clone());
        }
        peers.known.insert(id, addrs);
    }

    /// What we know of `id` now and whatever we hear of it for a while.
    pub(crate) fn resolve(&self, id: EndpointId) -> mpsc::Receiver<Addrs> {
        let (tx, rx) = mpsc::channel(8);
        let mut peers = self.peers();
        if let Some(addrs) = peers.known.get(&id) {
            let _ = tx.try_send(addrs.clone());
        }
        peers.waiting.retain(|(_, tx)| !tx.is_closed());
        peers.waiting.push((id, tx));
        rx
    }
}

/// The answer to a lookup: what `found` yields for the next [`RESOLVE_FOR`].
pub(crate) fn items(
    id: EndpointId,
    found: mpsc::Receiver<Addrs>,
) -> BoxStream<Result<Item, Error>> {
    let start = (found, Instant::now() + RESOLVE_FOR);
    let items = n0_future::stream::unfold(start, move |(mut rx, until)| async move {
        let addrs = tokio::time::timeout_at(until, rx.recv()).await.ok()??;
        let info = EndpointInfo::from_parts(id, EndpointData::from(addrs));
        Some((Ok(Item::new(info, "mdns", None)), (rx, until)))
    });
    Box::pin(items)
}

impl IrohTransport {
    /// The peers heard on the local network that no connection is open with. None where the app searches.
    pub async fn near(&self) -> HashMap<EndpointId, Heard> {
        let Some(shared) = &self.heard else {
            return HashMap::new();
        };
        let conns = self.conns.lock().await;
        let open = |id| conns.get(id).is_some_and(|c| c.close_reason().is_none());
        let peers = shared.peers();
        let near = peers.known.iter().filter(|(id, _)| !open(*id));
        near.map(|(id, _)| (*id, Heard(peers.emptied))).collect()
    }
}
