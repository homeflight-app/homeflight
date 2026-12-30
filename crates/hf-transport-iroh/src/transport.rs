mod dial;

use std::collections::HashMap;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use hf_proto::envelope::chunk::ObjectHeader;
use iroh::endpoint::presets::Minimal;
use iroh::endpoint::{
    AfterHandshakeOutcome, Connection, EndpointHooks, QuicTransportConfig, VarInt,
};
use iroh::endpoint::{BindOpts, Builder, PortmapperConfig};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMap, RelayMode, RelayUrl};
use tokio::io::AsyncRead;
use tokio::sync::{Mutex, Semaphore, mpsc};

use crate::config::{Allow, Config, is_n0_host};
use crate::frame::{Counters, IncomingObject, PathStats, SentObject, serve, write_object};
use crate::greet::Greetings;
use crate::names;
use crate::peers::Shared;
use crate::still::STILL;
use crate::told::Told;
use crate::{ALPN, Error, MAX_STREAMS, REFUSED_CODE};

const MAX_HANDSHAKES: usize = 64;

#[derive(Debug)]
struct Gate(Allow);

impl EndpointHooks for Gate {
    async fn after_handshake<'a>(&'a self, conn: &'a Connection) -> AfterHandshakeOutcome {
        if (self.0.0)(&conn.remote_id()) {
            AfterHandshakeOutcome::Accept
        } else {
            AfterHandshakeOutcome::Reject {
                error_code: VarInt::from_u32(REFUSED_CODE),
                reason: b"unknown device".to_vec(),
            }
        }
    }
}

type Conns = Arc<Mutex<HashMap<EndpointId, Connection>>>;

/// An iroh endpoint that sends and receives objects.
#[derive(Debug)]
pub struct IrohTransport {
    endpoint: Endpoint,
    incoming: Mutex<mpsc::Receiver<IncomingObject>>,
    incoming_tx: mpsc::WeakSender<IncomingObject>,
    pub(crate) conns: Conns,
    /// Our own search of the local network.
    pub(crate) heard: Option<Arc<Shared>>,
    relays: Vec<RelayUrl>,
    mdns: bool,
    counters: Arc<Counters>,
    pub(crate) greetings: Arc<Greetings>,
}

impl IrohTransport {
    /// Binds an endpoint and starts accepting connections from known devices.
    ///
    /// # Errors
    /// `PublicRelay` when a relay URL is n0's; `Bind` when the endpoint cannot be created.
    pub async fn bind(config: Config) -> Result<Self, Error> {
        if config.relays.iter().any(is_n0_host) {
            return Err(Error::PublicRelay);
        }
        let endpoint = bind_endpoint(&config).await?;
        let heard = if config.mdns {
            add_mdns(&endpoint, &config)
        } else {
            None
        };
        let counters = Arc::new(Counters::default());
        let greetings = Greetings::new(config.greet.clone());
        let (tx, rx) = mpsc::channel(MAX_STREAMS as usize);
        let incoming_tx = tx.downgrade();
        let conns: Conns = Arc::new(Mutex::new(HashMap::new()));
        tokio::spawn(accept_loop(
            endpoint.clone(),
            tx,
            counters.clone(),
            conns.clone(),
            greetings.clone(),
        ));
        Ok(IrohTransport {
            endpoint,
            incoming: Mutex::new(rx),
            incoming_tx,
            conns,
            heard,
            relays: config.relays,
            mdns: config.mdns,
            counters,
            greetings,
        })
    }

    /// The address others dial: node id, relay and direct addresses.
    #[must_use]
    pub fn addr(&self) -> EndpointAddr {
        self.endpoint.addr()
    }

    /// Our node id.
    #[must_use]
    pub fn id(&self) -> EndpointId {
        self.endpoint.id()
    }

    /// What the app registers in Bonjour for others to find us: the instance name and the IPv4 port.
    #[must_use]
    pub fn announcement(&self) -> Option<(String, u16)> {
        let mut bound = self.endpoint.bound_sockets().into_iter();
        let port = bound.find(SocketAddr::is_ipv4)?.port();
        let id = data_encoding::BASE32_NOPAD.encode(self.id().as_bytes());
        (!self.endpoint.is_closed()).then(|| (id.to_ascii_lowercase(), port))
    }

    /// The network may have changed: looks at it again, with new sockets if it did. A name that is
    /// being asked is asked again if the question from before fails.
    pub async fn look_now(&self) {
        if let Ok(names) = self.endpoint.dns_resolver() {
            names.reset();
        }
        self.endpoint.network_change().await;
    }

    /// The relays this endpoint knows. Only the ones in the configuration.
    #[must_use]
    pub fn relay_urls(&self) -> &[RelayUrl] {
        &self.relays
    }

    /// Pushes one object: `header.length` bytes of `reader` (§6.2 rule 3).
    ///
    /// # Errors
    /// `Connect` when the peer cannot be reached or refuses us; `Timeout` when it is connected and nothing
    /// moves for a minute; `Header`, `Length` or `Stream` otherwise.
    pub async fn send_object(
        &self,
        peer: impl Into<EndpointAddr>,
        header: &ObjectHeader,
        reader: impl AsyncRead + Unpin,
    ) -> Result<SentObject, Error> {
        self.send_object_within(peer, header, reader, STILL).await
    }

    /// [`IrohTransport::send_object`] with `still` as the longest time with no connection, or with nothing
    /// moving on it. However slow, what moves is not cut.
    ///
    /// # Errors
    /// As [`IrohTransport::send_object`].
    pub async fn send_object_within(
        &self,
        peer: impl Into<EndpointAddr>,
        header: &ObjectHeader,
        reader: impl AsyncRead + Unpin,
        still: Duration,
    ) -> Result<SentObject, Error> {
        let connected = tokio::time::timeout(still, self.connection(peer.into()));
        let conn = connected.await.map_err(|_| Error::Timeout)??;
        let sent = write_object(&conn, header, reader, still).await?;
        self.counters.add(sent.path, sent.bytes);
        Ok(sent)
    }

    /// The next object pushed by a known device; `None` once the endpoint is closed.
    pub async fn accept(&self) -> Option<IncomingObject> {
        self.incoming.lock().await.recv().await
    }

    /// Objects and bytes moved so far, per path kind.
    #[must_use]
    pub fn path_stats(&self) -> PathStats {
        self.counters.snapshot()
    }

    /// Connections currently tracked, for this crate's tests.
    #[cfg(test)]
    pub(crate) async fn tracked_connections(&self) -> usize {
        self.conns.lock().await.len()
    }

    /// Closes the endpoint.
    pub async fn close(&self) {
        self.endpoint.close().await;
    }
}

fn builder(config: &Config) -> Builder {
    let mode = if config.relays.is_empty() {
        RelayMode::Disabled
    } else {
        RelayMode::Custom(config.relays.iter().cloned().collect::<RelayMap>())
    };
    let quic = QuicTransportConfig::builder()
        .max_concurrent_uni_streams(VarInt::from_u32(MAX_STREAMS))
        .max_concurrent_bidi_streams(VarInt::from_u32(0))
        .build();
    let mut builder = Endpoint::builder(Minimal)
        .secret_key(config.secret_key.clone())
        .alpns(vec![ALPN.to_vec()])
        .relay_mode(mode)
        .dns_resolver(names::system())
        .transport_config(quic)
        .hooks(Gate(config.allow.clone()));
    if let Some(ca) = config.relay_ca.clone() {
        builder = builder.ca_tls_config(ca);
    }
    if !config.port_mapping {
        builder = builder.portmapper_config(PortmapperConfig::Disabled);
    }
    if !config.direct {
        builder = builder.clear_ip_transports();
    }
    builder
}

/// Where the app announces us (`Told`), IPv4 and IPv6 get the same port if possible: Bonjour gives one.
async fn bind_endpoint(config: &Config) -> Result<Endpoint, Error> {
    if config.told && config.direct {
        // Twice, in case the port is taken between the probe and the bind.
        for _ in 0..2 {
            if let Some(builder) = same_port(builder(config))
                && let Ok(endpoint) = builder.bind().await
            {
                return Ok(endpoint);
            }
        }
    }
    let bound = builder(config).bind().await;
    bound.map_err(|e| Error::Bind(e.to_string()))
}

fn same_port(builder: Builder) -> Option<Builder> {
    let probe = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    let port = probe.local_addr().ok()?.port();
    drop(probe);
    let v6_may_fail = BindOpts::default().set_is_required(false);
    let v4 = SocketAddr::from((Ipv4Addr::UNSPECIFIED, port));
    let v6 = SocketAddr::from((Ipv6Addr::UNSPECIFIED, port));
    let builder = builder.bind_addr(v4).ok()?;
    builder.bind_addr_with_opts(v6, v6_may_fail).ok()
}

/// Adds the local network search, which the endpoint drops when it closes.
fn add_mdns(endpoint: &Endpoint, config: &Config) -> Option<Arc<Shared>> {
    let services = endpoint.address_lookup().ok()?;
    #[cfg(not(target_os = "ios"))]
    if !config.told {
        let allow = config.allow.clone();
        let lan = crate::lan::Lan::allowing(endpoint.id(), allow);
        let heard = lan.shared();
        services.add(lan);
        return Some(heard);
    }
    let _ = config;
    services.add(Told::global());
    None
}

async fn accept_loop(
    ep: Endpoint,
    tx: mpsc::Sender<IncomingObject>,
    counters: Arc<Counters>,
    conns: Conns,
    greetings: Arc<Greetings>,
) {
    let permits = Arc::new(Semaphore::new(MAX_HANDSHAKES));
    while let Some(incoming) = ep.accept().await {
        let Ok(permit) = permits.clone().try_acquire_owned() else {
            continue;
        };
        let (tx, counters, conns) = (tx.clone(), counters.clone(), conns.clone());
        let greetings = greetings.clone();
        tokio::spawn(async move {
            let Ok(accepting) = incoming.accept() else {
                return;
            };
            let Ok(conn) = accepting.await else { return };
            drop(permit);
            // The handshake hook already rejected devices not in our cards; keep this one to answer on.
            conns.lock().await.insert(conn.remote_id(), conn.clone());
            spawn_close_watch(conns.clone(), conn.clone());
            serve(conn, tx, counters, greetings).await;
        });
    }
}

/// Drops a connection from `conns` once it closes, unless a newer one replaced it.
fn spawn_close_watch(conns: Conns, conn: Connection) {
    tokio::spawn(async move {
        let _ = conn.closed().await;
        let mut map = conns.lock().await;
        if map
            .get(&conn.remote_id())
            .is_some_and(|c| c.stable_id() == conn.stable_id())
        {
            map.remove(&conn.remote_id());
        }
    });
}
