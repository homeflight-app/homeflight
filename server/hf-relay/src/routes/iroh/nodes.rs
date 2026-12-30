//! The devices that [`super`] serves: those whose node id was proven in a `hello` (§8.4 rule 2), with the mailbox
//! that pays for what they receive.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use hf_proto::common::{Id16, PublicKey};
use tokio::sync::{Notify, Semaphore};
use tokio::time::timeout;

use crate::state::State;

/// Seconds a node id is still served after its last live connection ended.
const KEEP_SECS: u64 = 600;
/// A device opens both connections at once: how long its `hello` is waited for. Its iroh gives up after 10 s.
const WAIT: Duration = Duration::from_secs(3);
/// Connections of iroh's protocol of one node id: the one it uses, and one that it left and has not yet ended.
const RELAYED_MAX: usize = 2;
/// Devices that wait at once; one more is refused at once, and tries again by itself.
const WAITING_MAX: usize = 256;

struct Node {
    /// The mailbox of its last `hello`.
    mailbox: Id16,
    connections: usize,
    /// Its connections of iroh's protocol, and the address of the last one.
    relayed: usize,
    ip: Option<IpAddr>,
    /// When it is forgotten, once it has none of either.
    until: u64,
}

impl Node {
    fn connected(&self) -> bool {
        self.connections + self.relayed > 0
    }

    fn held(&self, now: u64) -> bool {
        self.connected() || self.until > now
    }
}

/// The proven node ids, in RAM only.
pub struct Nodes {
    cap: usize,
    table: Mutex<HashMap<PublicKey, Node>>,
    entered: Notify,
    waiting: Semaphore,
}

/// Keeps a node id in the table while its live connection lasts.
pub(crate) struct Entered(Arc<State>, PublicKey);

impl Drop for Entered {
    fn drop(&mut self) {
        let until = self.0.clock.now().saturating_add(KEEP_SECS);
        if let Some(node) = self.0.nodes.table().get_mut(&self.1) {
            node.connections -= 1;
            node.until = until;
        }
    }
}

/// Keeps a node id in the table, with its address, while its connection of iroh's protocol lasts.
pub(super) struct Relayed(Arc<State>, pub(super) PublicKey);

impl Drop for Relayed {
    fn drop(&mut self) {
        if let Some(node) = self.0.nodes.table().get_mut(&self.1) {
            node.relayed -= 1;
            node.ip = node.ip.filter(|_| node.relayed > 0);
        }
    }
}

impl Nodes {
    /// A table of at most `cap` node ids.
    #[must_use]
    pub fn new(cap: usize) -> Nodes {
        Nodes {
            cap,
            table: Mutex::default(),
            entered: Notify::new(),
            waiting: Semaphore::new(WAITING_MAX),
        }
    }

    fn table(&self) -> MutexGuard<'_, HashMap<PublicKey, Node>> {
        crate::lock(&self.table)
    }

    /// Adds a connection of a proven `id`, which `mailbox` pays for. A full table forgets the one gone for
    /// longest, never a connected one: `None` when all are.
    pub(crate) fn enter(state: &Arc<State>, id: PublicKey, mailbox: Id16) -> Option<Entered> {
        let (nodes, now) = (&state.nodes, state.clock.now());
        let mut t = nodes.table();
        if t.len() >= nodes.cap && !t.contains_key(&id) {
            t.retain(|_, n| n.held(now));
            if t.len() >= nodes.cap {
                let gone = t.iter().filter(|(_, n)| !n.connected());
                let first = gone.min_by_key(|(_, n)| n.until).map(|(id, _)| *id)?;
                t.remove(&first);
            }
        }
        let node = t.entry(id).or_insert(Node {
            mailbox,
            connections: 0,
            relayed: 0,
            ip: None,
            until: 0,
        });
        node.mailbox = mailbox;
        node.connections += 1;
        drop(t);
        nodes.entered.notify_waiters();
        Some(Entered(state.clone(), id))
    }

    /// Adds a connection of iroh's protocol from `ip` of a proven `id`; `None` when no `hello` comes soon, or it
    /// has [`RELAYED_MAX`] and none ends.
    pub(super) async fn relay(state: &Arc<State>, id: PublicKey, ip: IpAddr) -> Option<Relayed> {
        let nodes = &state.nodes;
        let add = || {
            let (now, mut t) = (state.clock.now(), nodes.table());
            let node = t
                .get_mut(&id)
                .filter(|n| n.held(now) && n.relayed < RELAYED_MAX)?;
            node.relayed += 1;
            node.ip = Some(ip);
            Some(Relayed(state.clone(), id))
        };
        if let Some(relayed) = add() {
            return Some(relayed);
        }
        let _permit = nodes.waiting.try_acquire().ok()?;
        let arrives = async {
            loop {
                // Made before looking, so one that enters in between is not missed.
                let entered = nodes.entered.notified();
                if let Some(relayed) = add() {
                    return relayed;
                }
                entered.await;
            }
        };
        timeout(WAIT, arrives).await.ok()
    }

    /// The mailbox and address of a device connected with iroh's protocol.
    pub(super) fn receiver(&self, id: &PublicKey) -> Option<(Id16, IpAddr)> {
        self.table().get(id).and_then(|n| Some((n.mailbox, n.ip?)))
    }

    /// Forgets the devices gone for long.
    pub fn sweep(&self, now: u64) {
        self.table().retain(|_, n| n.held(now));
    }
}
