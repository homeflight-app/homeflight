//! `hf-transport-relay`: the client of the relay pipe and the live connection (wire.md §8.2 to §8.6, §8.11,
//! §10.4). It registers a mailbox (proof of work), keeps `WS /v1/live` up with backoff and jitter, registers
//! token hashes again after each reconnect, presents quota and streams objects through the pipe in bounded
//! memory. It logs nothing and its errors carry no identifiers.

mod backoff;
mod client;
mod config;
mod core;
mod dial;
mod error;
#[cfg(test)]
mod events;
mod handshake;
mod http;
mod live;
mod look;
mod mailbox;
#[cfg(test)]
mod malformed;
mod pipe;
mod sender;
mod tls;

pub use crate::core::ConnectionState;
pub use client::{RelayClient, capabilities};
pub use config::{RelayConfig, RelayKeys};
pub use dial::websocket;
pub use error::ClientError;
pub use handshake::token_hash;
pub use http::{Described, described_get, described_put};
pub use live::Event;
pub use mailbox::MailboxClient;
pub use pipe::{ANSWER_FACTOR, Received};
pub use sender::{PairChannel, RelaySender};
