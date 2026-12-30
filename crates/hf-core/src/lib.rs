//! The Homeflight engine: state, pairing, sending and receiving. The apps and `hf-cli` are shells around it.
#![recursion_limit = "256"] // The send and guardian futures nest deep; newer compilers refuse the default.

pub mod api;
mod arrival;
pub mod card;
pub mod channel;
pub mod control;
pub mod error;
mod format;
pub mod fsx;
#[cfg(feature = "iroh")]
mod greeting;
mod guardian;
mod history;
mod invitations;
pub mod links;
pub mod lock;
mod mailbox_route;
mod names;
#[cfg(feature = "iroh")]
pub mod net;
mod notes;
pub mod origin_mark;
mod os_transfer;
pub mod outgoing;
pub mod parked;
pub mod partial;
pub mod peer;
mod permissions;
pub mod pipe;
pub mod push;
mod push_signer;
pub mod receive;
mod relations;
pub mod renew;
pub mod replies;
pub mod report;
pub mod route;
pub mod send;
pub mod service;
pub mod session;
pub mod source;
mod source_file;
pub mod start_over;
pub mod state;
pub mod transfers;
pub mod vault;

pub use error::Error;
