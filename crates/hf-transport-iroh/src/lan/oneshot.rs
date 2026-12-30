//! One-shot questions (RFC 6762 §6.7): asked of the group from a free port and answered to that port alone.
//! Windows' firewall lets nothing sent to the group reach us, but does let in an answer to a port that asked.
//! `swarm-discovery` answers only to the group, so the ear does it.

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::str::FromStr;
use std::sync::PoisonError;
use std::time::{Duration, Instant};

use hickory_proto::op::{Message, MessageType, OpCode, Query};
use hickory_proto::rr::rdata::{A, PTR, SRV, TXT};
use hickory_proto::rr::{DNSClass, Name, RData, Record, RecordType};
use socket2::SockRef;
use tokio::net::UdpSocket;
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio::time::{MissedTickBehavior, interval, sleep};

use super::ear::{GROUP_V4, PACKET, PORT};
use super::records::{FLUSH, SERVICE, hello};
use super::{TXT as VERSION, by_port};
use crate::peers::{Addrs, Shared};

/// How often it is asked; on a phone, which no such firewall shuts in, at the start and once a day: it costs
/// battery.
const ASK: Duration = if cfg!(target_os = "android") {
    Duration::from_hours(24)
} else {
    Duration::from_secs(2)
};
/// How long an answer counts, in seconds: at most 10 (§6.7).
const TTL: u32 = 10;
/// No asker, an address and port, is answered twice in this time, nor more than [`ASKERS`] in all.
const PAUSE: Duration = Duration::from_secs(1);
const ASKERS: usize = 32;

/// An IPv4 address of ours and the length of its network's prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Link {
    pub(super) addr: Ipv4Addr,
    pub(super) prefix: u8,
}

impl Link {
    fn has(self, ip: IpAddr) -> bool {
        let IpAddr::V4(ip) = ip else { return false };
        let apart = ip.to_bits() ^ self.addr.to_bits();
        apart.leading_zeros() >= self.prefix.into()
    }
}

/// Asks on each of `links` until the set is dropped; what is answered from the same link, unread.
pub(super) fn askers(links: &[Link]) -> (JoinSet<()>, mpsc::Receiver<(Vec<u8>, SocketAddr)>) {
    let (tx, rx) = mpsc::channel(32);
    let mut asking = JoinSet::new();
    for link in links {
        let (link, tx) = (*link, tx.clone());
        asking.spawn(async move {
            // Without it there is still what the ear hears.
            let _ = ask(link, tx).await;
        });
    }
    (asking, rx)
}

async fn ask(link: Link, answered: mpsc::Sender<(Vec<u8>, SocketAddr)>) -> io::Result<()> {
    let socket = UdpSocket::bind((link.addr, 0)).await?;
    SockRef::from(&socket).set_multicast_if_v4(&link.addr)?;
    socket.set_multicast_ttl_v4(255)?;
    let question = hello().ok_or(io::ErrorKind::InvalidData)?;
    let mut every = interval(ASK);
    every.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut buf = vec![0; PACKET];
    loop {
        tokio::select! {
            _ = every.tick() => {
                let _ = socket.send_to(&question, (GROUP_V4, PORT)).await;
            }
            got = socket.recv_from(&mut buf) => match got {
                // Under a flood some are lost: they are asked for again.
                Ok((n, from)) if link.has(from.ip()) => {
                    let _ = answered.try_send((buf[..n].to_vec(), from));
                }
                Ok(_) => {}
                Err(_) => sleep(Duration::from_millis(100)).await,
            }
        }
    }
}

/// Answers the one-shot questions of the own links.
pub(super) struct Answers {
    me: String,
    links: Vec<Link>,
    recent: HashMap<SocketAddr, Instant>,
}

impl Answers {
    pub(super) fn new(me: String, links: Vec<Link>) -> Self {
        Answers {
            me,
            links,
            recent: HashMap::new(),
        }
    }

    /// The answer to `packet` when it is a one-shot question for our service from a link of ours: our address
    /// on that link and nothing of the others.
    pub(super) fn to(
        &mut self,
        packet: &[u8],
        from: SocketAddr,
        shared: &Shared,
        now: Instant,
    ) -> Option<Vec<u8>> {
        let link = self.links.iter().find(|link| link.has(from.ip()))?;
        self.recent.retain(|_, at| *at + PAUSE > now);
        let too_soon = self.recent.contains_key(&from) || self.recent.len() >= ASKERS;
        if from.port() == PORT || from.port() == 0 || too_soon {
            return None;
        }
        let (id, question) = question(packet)?;
        let own = shared.own.lock().unwrap_or_else(PoisonError::into_inner);
        let own: Addrs = own.iter().filter(|a| link.has(a.ip())).copied().collect();
        let answer = answer(&self.me, id, question, &own)?;
        self.recent.insert(from, now);
        Some(answer)
    }
}

/// The id and the question of a packet that asks who has our service.
fn question(packet: &[u8]) -> Option<(u16, Query)> {
    let message = Message::from_vec(packet).ok()?;
    if message.metadata.message_type != MessageType::Query {
        return None;
    }
    let ours = |q: &Query| {
        matches!(q.query_type(), RecordType::PTR | RecordType::ANY)
            && (q.query_class() == DNSClass::IN || q.query_class() == FLUSH)
            && q.name().to_lowercase().to_ascii() == SERVICE
    };
    let question = message.queries.iter().find(|q| ours(q))?;
    Some((message.metadata.id, question.clone()))
}

/// The records `swarm-discovery` announces of `own`, all in one packet; `None` with no address.
fn answer(me: &str, id: u16, question: Query, own: &Addrs) -> Option<Vec<u8>> {
    let service = Name::from_str(SERVICE).ok()?;
    let instance = Name::from_str(me).ok()?.append_domain(&service).ok()?;
    let mut message = Message::new(id, MessageType::Response, OpCode::Query);
    message.metadata.authoritative = true;
    message.add_query(question);
    let record = |name: &Name, data| Record::from_rdata(name.clone(), TTL, data);
    message.add_answer(record(&service, RData::PTR(PTR(instance.clone()))));
    let version = format!("{}={}", VERSION.0, VERSION.1).into_bytes();
    let version = TXT::try_new(std::iter::once(version)).ok()?;
    message.add_answer(record(&instance, RData::TXT(version)));
    for (port, ips) in by_port(own) {
        let host = Name::from_str(&format!("{me}-{port}.local.")).ok()?;
        let srv = SRV::new(0, 0, port, host.clone());
        message.add_answer(record(&instance, RData::SRV(srv)));
        for ip in ips {
            if let IpAddr::V4(ip) = ip {
                message.add_additional(record(&host, RData::A(A(ip))));
            }
        }
    }
    (!own.is_empty()).then(|| message.to_vec().ok()).flatten()
}
