//! hf-transport-iroh: moves envelope objects between two devices over iroh (wire.md §6.1-§6.2).
//!
//! Direct path first (UDP, IPv4 and IPv6, port mapping through `UPnP`, `NAT-PMP` and `PCP`), through our own
//! `iroh-relay` otherwise. Nothing here decides what to deliver: it moves objects and reports the path used.

mod config;
mod error;
mod frame;
mod greet;
#[cfg(not(target_os = "ios"))]
mod lan;
mod names;
mod network;
mod peers;
mod still;
#[cfg(test)]
mod tests;
mod told;
mod transport;

pub use config::{Allow, Config, Greet, is_n0_host};
pub use error::Error;
pub use frame::{IncomingObject, PathKind, PathStats, SentObject};
pub use network::Network;
pub use peers::Heard;
pub use told::Told;
pub use transport::IrohTransport;

/// ALPN of the object protocol (§6.2 rule 1).
pub const ALPN: &[u8] = b"homeflight/1";

/// QUIC application error code for a connection from a node id that is not in a known card (§6.2 rule 2).
pub const REFUSED_CODE: u32 = 1;

/// Object streams in flight per connection and direction (§6.2 rule 4).
pub const MAX_STREAMS: u32 = 4;
