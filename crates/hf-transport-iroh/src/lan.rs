//! Finding peers on the local network: our own mDNS lookup over `swarm-discovery`, compatible with
//! `iroh-mdns-address-lookup` (same service, names and records). That one joins the multicast group once, on the
//! interface of the default route; this one joins on every interface that can, and starts over when they change.
//!
//! `swarm-discovery` announces and asks; what comes back is read by our own `ear`, the only source while it
//! runs, so that two sources never undo each other.
//!
//! One socket per interface is bound to `address:5353`, so a unicast reply meant for the system's own mDNS
//! daemon can reach us instead. `swarm-discovery` offers no other way; accepted for now.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Arc, PoisonError, Weak};
use std::time::{Duration, Instant};

use iroh::EndpointId;
use iroh::address_lookup::{AddressLookup, EndpointData, Error, Item};
use n0_future::boxed::BoxStream;
use n0_future::task::{self, AbortOnDropHandle};
use swarm_discovery::{Discoverer, DropGuard, IpClass};
use tokio::sync::watch;

use self::ear::Ear;
use self::oneshot::Link;
use crate::Allow;
#[cfg(test)]
use crate::peers::MAX_ADDRS;
use crate::peers::{Addrs, MAX_PEERS, Shared, items};
#[cfg(test)]
use std::net::SocketAddr;

mod ear;
mod oneshot;
mod records;
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;

const SERVICE: &str = "irohv1";
/// DNS-SD wants a TXT record for every instance (RFC 6763 §6.1) and Apple resolves none without it; the
/// library's lookup ignores keys it does not know.
const TXT: (&str, &str) = ("v", "1");
const CADENCE: Duration = Duration::from_millis(700);
const LOOK_EVERY: Duration = Duration::from_secs(15);
/// What the interfaces look like. Any difference means joining the group again.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Net {
    v4: BTreeSet<(u32, Link)>,
    /// Interfaces with IPv6; their addresses come and go and do not matter to the group.
    v6: BTreeSet<u32>,
    default: Option<u32>,
}

impl Net {
    fn addrs_v4(&self) -> Vec<Ipv4Addr> {
        let unique: BTreeSet<Ipv4Addr> = self.v4.iter().map(|(_, l)| l.addr).collect();
        unique.into_iter().collect()
    }

    fn links(&self) -> Vec<Link> {
        self.v4.iter().map(|(_, link)| *link).collect()
    }
}

fn choose(interfaces: &[netdev::Interface]) -> Net {
    let mut net = Net {
        default: interfaces.iter().find(|i| i.default).map(|i| i.index),
        ..Net::default()
    };
    let usable = |i: &&netdev::Interface| i.is_up() && !i.is_loopback() && i.is_multicast();
    for i in interfaces.iter().filter(usable) {
        net.v4.extend(i.ipv4.iter().map(|a| {
            let (addr, prefix) = (a.addr(), a.prefix_len());
            (i.index, Link { addr, prefix })
        }));
        if !i.ipv6.is_empty() {
            net.v6.insert(i.index);
        }
    }
    net
}

/// What we announce: every IP address, never our relay URL or anything else.
fn announced(data: &EndpointData) -> Addrs {
    data.ip_addrs().copied().collect()
}

/// A running discovery.
trait Running {
    fn alive(&self) -> bool;
    fn announce(&self, addrs: &Addrs);
}

struct Supervisor<R> {
    running: Option<R>,
    net: Net,
    addrs: Addrs,
}

impl<R> Default for Supervisor<R> {
    fn default() -> Self {
        Supervisor {
            running: None,
            net: Net::default(),
            addrs: Addrs::new(),
        }
    }
}

impl<R: Running> Supervisor<R> {
    /// Brings the discovery up to date: started again when the interfaces changed, it died, it is `stale` or
    /// it never started; otherwise only told our new addresses.
    fn look(
        &mut self,
        net: Net,
        addrs: Addrs,
        stale: bool,
        start: impl FnOnce(&[Ipv4Addr], &Addrs) -> Option<R>,
    ) {
        match &self.running {
            Some(running) if !stale && net == self.net && running.alive() => {
                if addrs != self.addrs {
                    running.announce(&addrs);
                }
            }
            _ => {
                self.running = None;
                self.running = start(&net.addrs_v4(), &addrs);
            }
        }
        self.net = net;
        self.addrs = addrs;
    }
}

struct Discovery {
    guard: DropGuard,
    /// Gone when `swarm-discovery` has stopped by itself and dropped our callback.
    alive: Weak<()>,
    ear: Option<Ear>,
}

impl Running for Discovery {
    fn alive(&self) -> bool {
        self.alive.strong_count() > 0 && self.ear.as_ref().is_none_or(Ear::alive)
    }

    fn announce(&self, addrs: &Addrs) {
        self.guard.remove_all();
        for (port, ips) in by_port(addrs) {
            self.guard.add(port, ips);
        }
        if !addrs.is_empty() {
            // `remove_all` forgot it; a constant this short cannot be refused.
            let _ = self
                .guard
                .set_txt_attribute(TXT.0.into(), Some(TXT.1.into()));
        }
    }
}

fn by_port(addrs: &Addrs) -> HashMap<u16, Vec<IpAddr>> {
    let mut ports: HashMap<u16, Vec<IpAddr>> = HashMap::new();
    for addr in addrs {
        ports.entry(addr.port()).or_default().push(addr.ip());
    }
    ports
}

/// The instances `swarm-discovery` has in its own list, which has no bound and no filter.
#[derive(Default)]
struct Listed(HashSet<String>);

impl Listed {
    /// Notes `id`, with addresses or gone; false once the list is past the bound.
    fn note(&mut self, id: &str, there: bool) -> bool {
        if !there {
            self.0.remove(id);
        } else if !self.0.contains(id) {
            if self.0.len() >= MAX_PEERS {
                return false;
            }
            self.0.insert(id.to_owned());
        }
        true
    }
}

#[cfg(test)]
fn discover(shared: &Arc<Shared>, v4: &[Ipv4Addr], addrs: &Addrs) -> Option<Discovery> {
    discover_on(shared, v4, &BTreeSet::new(), &[], addrs)
}

/// Starts `swarm-discovery` and the ear on the interfaces of `v4` and `v6`; with none, on the system's
/// default one.
fn discover_on(
    shared: &Arc<Shared>,
    v4: &[Ipv4Addr],
    v6: &BTreeSet<u32>,
    links: &[Link],
    addrs: &Addrs,
) -> Option<Discovery> {
    start(shared, v4, addrs, Ear::open(shared, v4, v6, links))
}

fn start(
    shared: &Arc<Shared>,
    v4: &[Ipv4Addr],
    addrs: &Addrs,
    ear: Option<Ear>,
) -> Option<Discovery> {
    let deaf = ear.is_none();
    let token = Arc::new(());
    let alive = Arc::downgrade(&token);
    let name = data_encoding::BASE32_NOPAD
        .encode(shared.me.as_bytes())
        .to_ascii_lowercase();
    let heard = shared.clone();
    let mut listed = Listed::default();
    let mut discoverer = Discoverer::new_interactive(SERVICE.to_owned(), name)
        .with_cadence(CADENCE)
        .with_ip_class(IpClass::Auto)
        .with_multicast_interfaces_v4(v4.to_vec())
        .with_callback(move |id, peer| {
            std::hint::black_box(&token);
            // A restart is the only thing that empties its list.
            if !listed.note(id, !peer.addrs().is_empty()) {
                heard.peers().crowded = true;
            }
            // It feeds the peers only when the ear could not be opened.
            if deaf {
                heard.heard(id, peer.addrs());
            }
        });
    for (port, ips) in by_port(addrs) {
        discoverer = discoverer.with_addrs(port, ips);
    }
    if !addrs.is_empty() {
        let txt = (TXT.0.to_owned(), Some(TXT.1.to_owned()));
        discoverer = discoverer.with_txt_attributes([txt]).ok()?;
    }
    let guard = discoverer.spawn(&tokio::runtime::Handle::current()).ok()?;
    Some(Discovery { guard, alive, ear })
}

/// Looks at the interfaces now and then, and whenever our addresses are published.
async fn keep_finding(shared: Arc<Shared>, mut published: watch::Receiver<Addrs>) {
    let mut supervisor = Supervisor::default();
    let mut net = Net::default();
    let mut started = Instant::now();
    loop {
        let addrs = published.borrow_and_update().clone();
        // Listing interfaces asks the system and can block.
        if let Ok(seen) = tokio::task::spawn_blocking(|| choose(&netdev::get_interfaces())).await {
            net = seen;
        }
        // However full, one restart each look and no more: publishing also wakes this loop.
        let crowded = shared.peers().crowded && started.elapsed() >= LOOK_EVERY;
        let (v6, links) = (net.v6.clone(), net.links());
        supervisor.look(net.clone(), addrs, crowded, |v4, addrs| {
            started = Instant::now();
            // Forgotten here and asked for at once by the new ear (`records::hello`).
            let mut peers = shared.peers();
            peers.known.clear();
            peers.emptied += 1;
            peers.crowded = false;
            drop(peers);
            discover_on(&shared, v4, &v6, &links, addrs)
        });
        if let Ok(Err(_)) = tokio::time::timeout(LOOK_EVERY, published.changed()).await {
            return;
        }
    }
}

/// The lookup an endpoint holds; dropping it, as `close` does, ends the search.
#[derive(Debug)]
pub(crate) struct Lan {
    shared: Arc<Shared>,
    published: watch::Sender<Addrs>,
    _task: AbortOnDropHandle<()>,
}

impl Lan {
    #[cfg(test)]
    pub(crate) fn new(me: EndpointId) -> Self {
        Self::allowing(me, Allow(Arc::new(|_| true)))
    }

    /// Must be called inside a tokio runtime. Only the ids `allow` takes are kept: anyone on the wifi can invent others.
    pub(crate) fn allowing(me: EndpointId, allow: Allow) -> Self {
        let shared = Arc::new(Shared::only(me, allow));
        let (published, watched) = watch::channel(Addrs::new());
        let task = task::spawn(keep_finding(shared.clone(), watched));
        Lan {
            shared,
            published,
            _task: AbortOnDropHandle::new(task),
        }
    }

    pub(crate) fn shared(&self) -> Arc<Shared> {
        self.shared.clone()
    }
}

impl AddressLookup for Lan {
    fn publish(&self, data: &EndpointData) {
        let addrs = announced(data);
        let own = &self.shared.own;
        own.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone_from(&addrs);
        self.published.send_replace(addrs);
    }

    fn resolve(&self, id: EndpointId) -> Option<BoxStream<Result<Item, Error>>> {
        Some(items(id, self.shared.resolve(id)))
    }
}
