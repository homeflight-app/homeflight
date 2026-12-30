//! The connection to a peer: one kept from before, one we dial, or one it dials meanwhile.

use std::time::Duration;

use bytes::Bytes;
use iroh::endpoint::{ConnectError, ConnectWithOptsError, Connection};
use iroh::{Endpoint, EndpointAddr, EndpointId, TransportAddr};

use super::{IrohTransport, spawn_close_watch};
use crate::config::is_n0_host;
use crate::frame::{serve, usable};
use crate::{ALPN, Error};

const REFUSAL_GRACE: Duration = Duration::from_millis(250);
const LOOKUP_RETRY_DELAY: Duration = Duration::from_millis(500);
const LOOKUP_RETRY_WINDOW: Duration = Duration::from_secs(10);
const HEARD_LOOK: Duration = Duration::from_millis(20);

impl IrohTransport {
    /// Connects to `peer` and keeps the connection, which what is pushed to it next goes on. One kept
    /// from before counts once the peer is heard on it. No time limit of its own.
    ///
    /// # Errors
    /// As [`IrohTransport::send_object`] when it cannot connect.
    pub async fn connect(&self, peer: &EndpointAddr) -> Result<(), Error> {
        let kept = self.conns.lock().await.get(&peer.id).cloned();
        if let Some(conn) = kept {
            let there = tokio::select! {
                there = answers(&conn) => there,
                // It started again and dialled us, or its other network did.
                _ = self.came(peer.id, Some(conn.stable_id())) => true,
            };
            if there {
                return Ok(());
            }
        }
        self.connection(peer.clone()).await.map(drop)
    }

    /// The address we dial: the peer's IP addresses and only the relay URLs of our own configuration.
    ///
    /// iroh dials every relay URL an address names, so one taken from a device card could point us at
    /// someone else's relay (n0's, for one). Custom transport addresses are not kept: we configure none.
    fn dial_addr(&self, peer: &EndpointAddr) -> EndpointAddr {
        let addrs = peer.ip_addrs().copied().map(TransportAddr::Ip).chain(
            peer.relay_urls()
                .filter(|url| !is_n0_host(url) && self.relays.contains(url))
                .cloned()
                .map(TransportAddr::Relay),
        );
        EndpointAddr::from_parts(peer.id, addrs)
    }

    /// Waits for a usable connection to `peer`, whoever dialled it, that is not `but`.
    async fn came(&self, peer: EndpointId, but: Option<usize>) -> Connection {
        loop {
            let kept = self.conns.lock().await.get(&peer).cloned();
            if let Some(conn) = kept.filter(|c| Some(c.stable_id()) != but && usable(c)) {
                return conn;
            }
            tokio::time::sleep(HEARD_LOOK).await;
        }
    }

    /// Dials `peer` and serves the connection. It borrows nothing: it may outlive who wanted it.
    fn dialled(
        &self,
        peer: &EndpointAddr,
    ) -> impl Future<Output = Result<Connection, Error>> + Send + 'static {
        let dial = dial(self.endpoint.clone(), self.dial_addr(peer), self.mdns);
        let (tx, counters) = (self.incoming_tx.clone(), self.counters.clone());
        let greetings = self.greetings.clone();
        async move {
            let conn = dial.await?;
            // A dialled connection is served too: the peer answers on it (§6.2 rule 5). From the start:
            // what it pushes is confirmed as soon as it is here, read or not.
            let tx = tx.upgrade().ok_or(Error::Closed)?;
            tokio::spawn(serve(conn.clone(), tx, counters, greetings));
            // A device that does not know us closes the connection with code 1 right after the handshake;
            // give that close time to arrive so that we do not push an object into a refusal.
            if let Ok(reason) = tokio::time::timeout(REFUSAL_GRACE, conn.closed()).await {
                return Err(Error::Connect(format!("closed by peer: {reason}")));
            }
            Ok(conn)
        }
    }

    pub(super) async fn connection(&self, peer: EndpointAddr) -> Result<Connection, Error> {
        if let Some(c) = self.conns.lock().await.get(&peer.id).cloned()
            && usable(&c)
        {
            return Ok(c);
        }
        let mut dialled = Box::pin(self.dialled(&peer));
        // The peer may dial us while we dial where it no longer is.
        let conn = tokio::select! {
            biased;
            conn = self.came(peer.id, None) => {
                // The dial goes on: cut just as the peer takes it, the peer would forget the other one.
                tokio::spawn(dialled);
                return Ok(conn);
            }
            conn = &mut dialled => conn?,
        };
        let mut conns = self.conns.lock().await;
        if let Some(c) = conns.get(&peer.id).filter(|c| usable(c)) {
            return Ok(c.clone());
        }
        conns.insert(peer.id, conn.clone());
        drop(conns);
        spawn_close_watch(self.conns.clone(), conn.clone());
        Ok(conn)
    }
}

/// Dials `peer`, retrying while mDNS (`mdns`) has not yet found an address for it.
async fn dial(endpoint: Endpoint, peer: EndpointAddr, mdns: bool) -> Result<Connection, Error> {
    let deadline = tokio::time::Instant::now() + LOOKUP_RETRY_WINDOW;
    loop {
        let attempt = endpoint.connect(peer.clone(), ALPN).await;
        let retry =
            mdns && matches!(
                &attempt,
                Err(ConnectError::Connect {
                    source: ConnectWithOptsError::NoAddress { .. },
                    ..
                })
            ) && tokio::time::Instant::now() + LOOKUP_RETRY_DELAY <= deadline;
        match attempt {
            Ok(conn) => return Ok(conn),
            Err(_) if retry => tokio::time::sleep(LOOKUP_RETRY_DELAY).await,
            Err(e) => return Err(Error::Connect(e.to_string())),
        }
    }
}

/// Whether the peer is still on `conn`: an empty datagram, which nobody there reads, asks for an
/// acknowledgement; then anything heard from it will do. `false` once the connection closes.
async fn answers(conn: &Connection) -> bool {
    let heard = conn.stats().udp_rx.datagrams;
    // One that takes no datagrams is still heard by its keep-alive.
    let _ = conn.send_datagram(Bytes::new());
    while conn.close_reason().is_none() {
        if conn.stats().udp_rx.datagrams > heard {
            return true;
        }
        tokio::time::sleep(HEARD_LOOK).await;
    }
    false
}
