//! Devices that speak iroh's relay protocol.
#![allow(dead_code)]

use hf_crypto::keys::{MailboxKey, NodeKey};
use hf_proto::relay::{LiveToClient, Registration};
use hf_relay::config::Config;
use hf_relay::state::{Clock, State};
use iroh::dns::DnsResolver;
use iroh::{RelayUrl, SecretKey};
use iroh_relay::client::{Client, ClientBuilder};
use iroh_relay::http::ProtocolVersion;
use iroh_relay::tls::{CaTlsConfig, default_provider};
use tokio::net::TcpListener;

use super::{Device, START, Server};

/// A relay that announces itself as the iroh relay.
pub async fn start_iroh(mut config: Config) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    config.iroh_relay = Some(format!("http://{addr}"));
    let (clock, time) = Clock::manual(START);
    let state = State::new(config, clock).unwrap();
    tokio::spawn(hf_relay::serve(listener, state.clone()));
    Server { addr, state, time }
}

pub fn seed(n: u8) -> [u8; 32] {
    [n; 32]
}

/// The connection of iroh's protocol of the device of seed `n`; `None` when it is refused.
pub async fn dial(s: &Server, n: u8) -> Option<Client> {
    let url: RelayUrl = format!("http://{}", s.addr).parse().unwrap();
    let tls = CaTlsConfig::default().client_config(default_provider());
    ClientBuilder::new(url, SecretKey::from_bytes(&seed(n)), DnsResolver::new())
        .tls_client_config(tls.unwrap())
        .min_protocol_version(ProtocolVersion::V3)
        .connect()
        .await
        .ok()
}

/// A device connected with the node key of seed `n`.
pub async fn connected(s: &Server, n: u8) -> Device {
    let mut d = Device::connect(s, MailboxKey::generate().unwrap()).await;
    d.node = NodeKey::from_seed(&seed(n));
    let solution = d.solve(&s.state.config);
    d.send_hello(d.hello(Some(Registration::Pow(solution))))
        .await;
    assert!(matches!(d.recv().await, Some(LiveToClient::Welcome(_))));
    d
}
