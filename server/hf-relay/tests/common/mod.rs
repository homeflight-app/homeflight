//! Test harness: an in-process relay on a local port and a device that speaks `WS /v1/live`.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]

pub mod iroh;

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use futures_util::{SinkExt, StreamExt};
use hf_crypto::keys::{MailboxKey, NodeKey, Signer};
use hf_crypto::pow;
use hf_proto::Error;
use hf_proto::relay::{
    LiveChallenge, LiveHello, LiveToClient, LiveToRelay, PowParams, PowSolution, Registration,
};
use hf_relay::config::Config;
use hf_relay::state::{Clock, State};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

pub const ORIGIN: &str = "https://127.0.0.9:8443";
pub const START: u64 = 1_800_000_000;

pub struct Server {
    pub addr: SocketAddr,
    pub state: Arc<State>,
    pub time: Arc<AtomicU64>,
}

pub fn config() -> Config {
    let mut c = Config {
        origin: ORIGIN.to_owned(),
        ..Config::default()
    };
    c.pow.memory_kib = 8;
    c.pow.bits = 6;
    c
}

pub async fn start(config: Config) -> Server {
    let (clock, time) = Clock::manual(START);
    let state = State::new(config, clock).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(hf_relay::serve(listener, state.clone()));
    Server { addr, state, time }
}

pub struct Device {
    pub mailbox: MailboxKey,
    pub node: NodeKey,
    pub socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    pub challenge: LiveChallenge,
}

pub fn params(config: &Config) -> PowParams {
    PowParams {
        memory_kib: config.pow.memory_kib,
        iterations: config.pow.iterations,
        bits: config.pow.bits,
        ext: hf_proto::common::Ext::default(),
    }
}

impl Device {
    /// Connects and reads the challenge.
    pub async fn connect(server: &Server, mailbox: MailboxKey) -> Device {
        Device::connect_with(server, mailbox, &[]).await
    }

    /// Connects with extra request headers.
    pub async fn connect_with(
        server: &Server,
        mailbox: MailboxKey,
        headers: &[(&'static str, &str)],
    ) -> Device {
        let url = format!("ws://{}/v1/live", server.addr);
        let mut req = url.into_client_request().unwrap();
        req.headers_mut()
            .insert("Sec-WebSocket-Protocol", "homeflight.v1".parse().unwrap());
        for (k, v) in headers {
            req.headers_mut().insert(*k, v.parse().unwrap());
        }
        let (socket, _) = tokio_tungstenite::connect_async(req).await.unwrap();
        let mut d = Device {
            mailbox,
            node: NodeKey::generate().unwrap(),
            socket,
            challenge: LiveChallenge::default(),
        };
        let first = d.recv().await;
        d.challenge = match first {
            Some(LiveToClient::Challenge(c)) => Some(c),
            _ => None,
        }
        .expect("the relay sends a challenge");
        d
    }

    pub async fn recv(&mut self) -> Option<LiveToClient> {
        loop {
            match self.socket.next().await? {
                Ok(Message::Binary(b)) => return Some(LiveToClient::decode(&b).unwrap()),
                Ok(Message::Close(_)) | Err(_) => return None,
                Ok(_) => {}
            }
        }
    }

    /// A binary message as it is, for frames this build does not write.
    pub async fn send_raw(&mut self, bytes: &[u8]) {
        self.socket
            .send(Message::Binary(bytes.to_vec().into()))
            .await
            .unwrap();
    }

    pub async fn send(&mut self, frame: &LiveToRelay) {
        self.socket
            .send(Message::Binary(frame.encode().into()))
            .await
            .unwrap();
    }

    pub fn solve(&self, config: &Config) -> PowSolution {
        let pk = self.mailbox.public();
        pow::solve(&params(config), &pk, &self.challenge.registration, |_| true)
            .unwrap()
            .unwrap()
    }

    pub fn hello(&self, registration: Option<Registration>) -> LiveHello {
        let pk = self.mailbox.public();
        let node_id = self.node.public();
        let nonce = &self.challenge.nonce;
        LiveHello {
            mailbox_key: pk,
            sig: self.mailbox.sign_live_hello(nonce, ORIGIN, &node_id),
            node_id,
            registration,
            node_sig: self.node.sign_live_hello_proof(nonce, ORIGIN, &pk),
            ..LiveHello::default()
        }
    }

    pub async fn send_hello(&mut self, hello: LiveHello) {
        self.send(&LiveToRelay::Hello(Box::new(hello))).await;
    }

    /// The `error` frame the relay sent, as its code.
    pub async fn expect_error(&mut self) -> Error {
        match self.recv().await {
            Some(LiveToClient::Error(e)) => Some(e.code),
            _ => None,
        }
        .expect("the relay sends an error frame")
    }
}
