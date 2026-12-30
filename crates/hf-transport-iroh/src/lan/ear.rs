//! Our own socket on the mDNS group beside `swarm-discovery`, which only reads a SRV among the answers and
//! an address among the additionals of the same packet. What it hears goes to the peers through `heard`.

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;

use std::collections::BTreeSet;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use n0_future::task::{self, AbortOnDropHandle};
use socket2::{Domain, Protocol, SockRef, Socket, Type};
use tokio::net::UdpSocket;

use super::oneshot::{Answers, Link, askers};
use super::records::{Heard, Records, hello};
use crate::peers::Shared;

pub(super) const PORT: u16 = 5353;
pub(super) const GROUP_V4: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
const GROUP_V6: Ipv6Addr = Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 0, 0xfb);
/// The largest mDNS message (RFC 6762 §17).
pub(super) const PACKET: usize = 9000;
/// Receive errors in a row that end the ear; one alone, such as an oversized datagram on Windows, does not.
const ERRORS: u32 = 8;

/// Listening until dropped.
pub(super) struct Ear(AbortOnDropHandle<()>);

impl Ear {
    /// Joins the group on the interfaces of `v4` and `v6`, or the system's default. `None` without IPv4.
    /// On `links` it also asks from a free port and answers who does.
    pub(super) fn open(
        shared: &Arc<Shared>,
        v4: &[Ipv4Addr],
        v6: &BTreeSet<u32>,
        links: &[Link],
    ) -> Option<Self> {
        let sockets = Sockets {
            v4: listen_v4(v4).ok()?,
            v6: listen_v6(v6).ok(),
            from_v4: v4.to_vec(),
            from_v6: v6.clone(),
        };
        let task = task::spawn(listen(shared.clone(), sockets, links.to_vec()));
        Some(Ear(AbortOnDropHandle::new(task)))
    }

    pub(super) fn alive(&self) -> bool {
        !self.0.is_finished()
    }
}

struct Sockets {
    v4: UdpSocket,
    v6: Option<UdpSocket>,
    from_v4: Vec<Ipv4Addr>,
    from_v6: BTreeSet<u32>,
}

impl Sockets {
    /// Sends a query to the group on every interface; a failure only means no answer from there.
    async fn ask(&self, query: &[u8]) {
        for from in &self.from_v4 {
            let _ = SockRef::from(&self.v4).set_multicast_if_v4(from);
            let _ = self.v4.send_to(query, (GROUP_V4, PORT)).await;
        }
        if self.from_v4.is_empty() {
            let _ = self.v4.send_to(query, (GROUP_V4, PORT)).await;
        }
        let Some(v6) = &self.v6 else { return };
        for index in &self.from_v6 {
            let _ = SockRef::from(v6).set_multicast_if_v6(*index);
            let _ = v6.send_to(query, (GROUP_V6, PORT)).await;
        }
    }
}

/// A socket on port 5353 beside the system's own daemon.
fn shared_port(domain: Domain, any: SocketAddr) -> io::Result<Socket> {
    let socket = Socket::new(domain, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    #[cfg(unix)]
    socket.set_reuse_port(true)?;
    if domain == Domain::IPV6 {
        socket.set_only_v6(true)?;
    }
    socket.bind(&any.into())?;
    socket.set_nonblocking(true)?;
    Ok(socket)
}

fn listen_v4(interfaces: &[Ipv4Addr]) -> io::Result<UdpSocket> {
    let socket = shared_port(Domain::IPV4, (Ipv4Addr::UNSPECIFIED, PORT).into())?;
    // With no network there is nothing to join yet; a change of interfaces starts over.
    for interface in interfaces {
        let _ = socket.join_multicast_v4(&GROUP_V4, interface);
    }
    if interfaces.is_empty() {
        let _ = socket.join_multicast_v4(&GROUP_V4, &Ipv4Addr::UNSPECIFIED);
    }
    socket.set_multicast_ttl_v4(255)?;
    UdpSocket::from_std(socket.into())
}

fn listen_v6(interfaces: &BTreeSet<u32>) -> io::Result<UdpSocket> {
    let socket = shared_port(Domain::IPV6, (Ipv6Addr::UNSPECIFIED, PORT).into())?;
    for index in interfaces {
        let _ = socket.join_multicast_v6(&GROUP_V6, *index);
    }
    if interfaces.is_empty() {
        let _ = socket.join_multicast_v6(&GROUP_V6, 0);
    }
    socket.set_multicast_hops_v6(255)?;
    UdpSocket::from_std(socket.into())
}

async fn receive(socket: Option<&UdpSocket>, buf: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
    match socket {
        Some(socket) => socket.recv_from(buf).await,
        None => std::future::pending().await,
    }
}

/// Ends when a socket keeps failing: `Discovery` is then found dead and started again.
async fn listen(shared: Arc<Shared>, sockets: Sockets, links: Vec<Link>) {
    let me = data_encoding::BASE32_NOPAD.encode(shared.me.as_bytes());
    let me = me.to_ascii_lowercase();
    let mut records = Records::only(&me, shared.allow.clone());
    let (_asking, mut answered) = askers(&links);
    let mut answers = Answers::new(me, links);
    let (mut one, mut two) = (vec![0; PACKET], vec![0; PACKET]);
    let mut every = tokio::time::interval(Duration::from_secs(1));
    let mut errors = 0;
    if let Some(query) = hello() {
        sockets.ask(&query).await;
    }
    while errors < ERRORS {
        let got = tokio::select! {
            got = receive(Some(&sockets.v4), &mut one) => got.map(|(n, from)| (&one[..n], from)),
            got = receive(sockets.v6.as_ref(), &mut two) => got.map(|(n, from)| (&two[..n], from)),
            Some((packet, from)) = answered.recv() => {
                let heard = take(&mut records, &packet, from);
                tell(&shared, &records, heard);
                continue;
            }
            _ = every.tick() => {
                let now = Instant::now();
                let lapsed = records.tick(now);
                tell(&shared, &records, lapsed);
                // Questions go out by the clock, never in answer to a packet.
                if let Some(query) = records.ask(now) {
                    sockets.ask(&query).await;
                }
                continue;
            }
        };
        match got {
            Ok((packet, from)) => {
                errors = 0;
                if let Some(answer) = answers.to(packet, from, &shared, Instant::now()) {
                    let _ = sockets.v4.send_to(&answer, from).await;
                }
                let heard = take(&mut records, packet, from);
                tell(&shared, &records, heard);
            }
            Err(_) => errors += 1,
        }
    }
}

// An ear being stopped may be in here on another thread just after the peers were cleared for its
// successor: such a late address stays until the successor says otherwise or the next restart.
fn tell(shared: &Shared, records: &Records, heard: Vec<Heard>) {
    for (label, addrs) in heard {
        shared.heard(&label, &addrs);
    }
    if records.full() {
        shared.peers().crowded = true;
    }
}

/// Answers from another port are not mDNS (RFC 6762 §6), nor is IPv6 from beyond the link (§11).
fn take(records: &mut Records, packet: &[u8], from: SocketAddr) -> Vec<Heard> {
    let far = matches!(from.ip(), IpAddr::V6(v6) if !v6.is_unicast_link_local());
    if from.port() != PORT || far {
        return Vec::new();
    }
    records.take_from(packet, from.ip(), Instant::now())
}
