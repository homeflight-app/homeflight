//! Reads mDNS answers as RFC 6762 and 6763 let anyone write them, Apple included: any section, any order,
//! split over packets. Everything here comes from strangers on the network, so every table is bounded.

mod ask;
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::net::IpAddr;
use std::str::FromStr;
use std::time::{Duration, Instant};

use hickory_proto::op::{Message, MessageType};
use hickory_proto::rr::{DNSClass, Name, RData, Record};
use iroh::EndpointId;

use crate::Allow;
use crate::peers::MAX_ADDRS;

use self::ask::Asked;
pub(super) use self::ask::hello;

pub(super) const SERVICE: &str = "_irohv1._udp.local.";
const MAX_INSTANCES: usize = 256;
const MAX_HOSTS: usize = 256;
const MAX_SRV: usize = 4;
/// A stranger's TTL counts for no more than this (RFC 6762 §10 recommends 75 minutes).
const MAX_TTL: Duration = Duration::from_mins(75);
/// The cache-flush bit on top of class IN (RFC 6762 §10.2).
pub(super) const FLUSH: DNSClass = DNSClass::Unknown(0x8001);
/// Records this much older than a cache-flush one go (RFC 6762 §10.2).
const FLUSH_AGE: Duration = Duration::from_secs(1);
/// What stays missing is asked for again this long after the last try, while the peer shows itself.
const ASK_AGAIN: Duration = Duration::from_mins(1);

/// An instance label and all its addresses; none means it is gone.
pub(super) type Heard = (String, Vec<(IpAddr, u16)>);

#[derive(Clone, Copy)]
struct Life {
    since: Instant,
    until: Instant,
    /// Who said it: a cache-flush only drops what the same source said, as a device on two interfaces tells
    /// each one's addresses from its own.
    from: IpAddr,
}

impl Life {
    fn flushed(&self, by: &Life) -> bool {
        self.from == by.from && self.since + FLUSH_AGE <= by.since
    }
}

struct Srv {
    host: Name,
    port: u16,
    life: Life,
    /// For its host's addresses.
    asked: Asked,
}

struct Instance {
    ptr_until: Instant,
    /// Oldest first.
    srv: Vec<Srv>,
    asked: Asked,
    /// The addresses last said.
    said: BTreeSet<(IpAddr, u16)>,
}

pub(super) struct Records {
    me: String,
    /// Only paired devices take a place: anyone on the wifi can invent ids.
    allow: Allow,
    instances: HashMap<String, Instance>,
    /// Oldest address first.
    hosts: HashMap<Name, Vec<(IpAddr, Life)>>,
    full: bool,
}

impl Records {
    #[cfg(test)]
    pub(super) fn new(me: &str) -> Self {
        Self::only(me, Allow(std::sync::Arc::new(|_| true)))
    }

    pub(super) fn only(me: &str, allow: Allow) -> Self {
        Records {
            me: me.to_owned(),
            allow,
            instances: HashMap::new(),
            hosts: HashMap::new(),
            full: false,
        }
    }

    #[cfg(test)]
    pub(super) fn take(&mut self, packet: &[u8], now: Instant) -> Vec<Heard> {
        self.take_from(packet, std::net::Ipv4Addr::UNSPECIFIED.into(), now)
    }

    /// An instance was turned away.
    pub(super) fn full(&self) -> bool {
        self.full
    }

    /// Takes one packet in and says which instances it changed.
    pub(super) fn take_from(&mut self, packet: &[u8], from: IpAddr, now: Instant) -> Vec<Heard> {
        let Ok(message) = Message::from_vec(packet) else {
            return Vec::new();
        };
        if message.metadata.message_type != MessageType::Response {
            return Vec::new();
        }
        let all = || {
            let sections = message.answers.iter().chain(&message.authorities);
            sections
                .chain(&message.additionals)
                .filter(|r| r.dns_class == DNSClass::IN || r.dns_class == FLUSH)
        };
        let life = |ttl: u32| Life {
            since: now,
            until: now + Duration::from_secs(ttl.into()).min(MAX_TTL),
            from,
        };
        let mut touched = BTreeSet::new();
        // Services first, so that the hosts they name are the ones kept when the table is full.
        for record in all() {
            self.service(record, life(record.ttl), &mut touched);
        }
        // Gathered once a packet: once per address would let a flood cost seconds.
        let named: HashSet<Name> = self
            .instances
            .values()
            .flat_map(|i| i.srv.iter().map(|s| s.host.clone()))
            .collect();
        let mut hosts = HashSet::new();
        for record in all() {
            self.address(record, life(record.ttl), &named, &mut hosts);
        }
        for (label, instance) in &mut self.instances {
            for srv in instance.srv.iter_mut().filter(|s| hosts.contains(&s.host)) {
                // Answered: it may be asked for again once it lapses.
                srv.asked = Asked::default();
                touched.insert(label.clone());
            }
        }
        self.changed(touched)
    }

    /// The label of `name` when it is a paired device's instance of our service.
    fn label(&self, name: &Name) -> Option<String> {
        if name.base_name() != Name::from_str(SERVICE).ok()? {
            return None;
        }
        let label = std::str::from_utf8(name.iter().next()?).ok()?;
        let label = label.to_ascii_lowercase();
        if self.instances.contains_key(&label) {
            return Some(label);
        }
        if label.len() != 52 || label == self.me {
            return None;
        }
        let id = label.parse::<EndpointId>().ok()?;
        (self.allow.0)(&id).then_some(label)
    }

    fn instance(&mut self, label: &str, now: Instant) -> Option<&mut Instance> {
        if !self.instances.contains_key(label) && self.instances.len() >= MAX_INSTANCES {
            let bare = self.instances.iter().find(|(_, i)| i.srv.is_empty());
            let Some(bare) = bare.map(|(label, _)| label.clone()) else {
                self.full = true;
                return None;
            };
            self.instances.remove(&bare);
        }
        let new = || Instance {
            ptr_until: now,
            srv: Vec::new(),
            asked: Asked::default(),
            said: BTreeSet::new(),
        };
        Some(self.instances.entry(label.to_owned()).or_insert_with(new))
    }

    /// PTR and SRV. A TTL of 0 is a goodbye (RFC 6762 §10.1): it only removes.
    fn service(&mut self, record: &Record, life: Life, touched: &mut BTreeSet<String>) {
        let now = life.since;
        match &record.data {
            RData::PTR(ptr) if record.name.to_lowercase().to_ascii() == SERVICE => {
                let Some(label) = self.label(&ptr.0) else {
                    return;
                };
                if record.ttl == 0 {
                    // Said at once: there is no instance left to compare with.
                    if self.instances.remove(&label).is_some() {
                        touched.insert(label);
                    }
                    return;
                }
                let Some(instance) = self.instance(&label, now) else {
                    return;
                };
                instance.ptr_until = life.until;
                instance.asked.revive(now);
                for srv in &mut instance.srv {
                    srv.asked.revive(now);
                }
                touched.insert(label);
            }
            RData::SRV(srv) if srv.port != 0 => {
                let Some(label) = self.label(&record.name) else {
                    return;
                };
                let host = srv.target.to_lowercase();
                let same = |s: &Srv| s.host == host && s.port == srv.port;
                if record.ttl == 0 {
                    if let Some(instance) = self.instances.get_mut(&label) {
                        instance.srv.retain(|s| !same(s));
                        touched.insert(label);
                    }
                    return;
                }
                let Some(instance) = self.instance(&label, now) else {
                    return;
                };
                // Kept over the flush and the repeat, or each would start the questions again.
                let mut asked = instance.srv.iter().find(|s| same(s)).map(|s| s.asked);
                if record.dns_class == FLUSH {
                    instance.srv.retain(|s| !s.life.flushed(&life));
                }
                instance.srv.retain(|s| !same(s));
                if let Some(asked) = &mut asked {
                    asked.revive(now);
                }
                if instance.srv.len() >= MAX_SRV {
                    instance.srv.remove(0);
                }
                instance.asked = Asked::default();
                instance.srv.push(Srv {
                    host,
                    port: srv.port,
                    life,
                    asked: asked.unwrap_or_default(),
                });
                touched.insert(label);
            }
            _ => {}
        }
    }

    /// A and AAAA, kept also for hosts no SRV has named yet: the order is anyone's.
    fn address(
        &mut self,
        record: &Record,
        life: Life,
        named: &HashSet<Name>,
        touched: &mut HashSet<Name>,
    ) {
        let ip: IpAddr = match &record.data {
            RData::A(a) => a.0.into(),
            RData::AAAA(a) => a.0.into(),
            _ => return,
        };
        // A link-local address cannot be dialled without knowing the interface.
        let link_local = matches!(ip, IpAddr::V6(v6) if v6.is_unicast_link_local());
        if link_local || ip.is_unspecified() || ip.is_multicast() {
            return;
        }
        let host = record.name.to_lowercase();
        let goodbye = record.ttl == 0;
        if !self.hosts.contains_key(&host) && (goodbye || !self.make_room(&host, named)) {
            return;
        }
        let addrs = self.hosts.entry(host.clone()).or_default();
        if record.dns_class == FLUSH {
            addrs.retain(|(a, l)| a.is_ipv4() != ip.is_ipv4() || !l.flushed(&life));
        }
        addrs.retain(|(a, _)| *a != ip);
        if !goodbye {
            if addrs.len() >= MAX_ADDRS {
                addrs.remove(0);
            }
            addrs.push((ip, life));
        }
        if addrs.is_empty() {
            self.hosts.remove(&host);
        }
        touched.insert(host);
    }

    /// Room for a new host: one no SRV names gives way, to anyone.
    fn make_room(&mut self, host: &Name, named: &HashSet<Name>) -> bool {
        if self.hosts.len() < MAX_HOSTS {
            return true;
        }
        let spare = self.hosts.keys().find(|h| !named.contains(h)).cloned();
        if let Some(spare) = spare {
            return self.hosts.remove(&spare).is_some();
        }
        // Every one is named: a named newcomer still does not push one out.
        self.full |= named.contains(host);
        false
    }

    /// Of `labels`, those whose addresses are not what was last said, the newest first: there are only so
    /// many places further on.
    fn changed(&mut self, labels: BTreeSet<String>) -> Vec<Heard> {
        let mut changed = Vec::new();
        for label in labels {
            let Some(instance) = self.instances.get_mut(&label) else {
                changed.push((label, Vec::new()));
                continue;
            };
            let mut addrs = Vec::new();
            for srv in instance.srv.iter().rev() {
                let ips = self.hosts.get(&srv.host).map(Vec::as_slice);
                let ips = ips.unwrap_or_default().iter().rev();
                addrs.extend(ips.map(|(ip, _)| (*ip, srv.port)));
            }
            let set: BTreeSet<_> = addrs.iter().copied().collect();
            if set != instance.said {
                instance.said = set;
                changed.push((label, addrs));
            }
        }
        changed
    }

    /// Drops what has outlived its TTL.
    pub(super) fn tick(&mut self, now: Instant) -> Vec<Heard> {
        let mut lapsed = BTreeSet::new();
        self.hosts.retain(|host, addrs| {
            let before = addrs.len();
            addrs.retain(|(_, l)| l.until > now);
            if addrs.len() < before {
                lapsed.insert(host.clone());
            }
            !addrs.is_empty()
        });
        let mut touched = BTreeSet::new();
        self.instances.retain(|label, instance| {
            let before = instance.srv.len();
            instance.srv.retain(|s| s.life.until > now);
            let lost = instance.srv.len() < before;
            if lost || instance.srv.iter().any(|s| lapsed.contains(&s.host)) {
                touched.insert(label.clone());
            }
            !instance.srv.is_empty() || instance.ptr_until > now
        });
        self.changed(touched)
    }
}
