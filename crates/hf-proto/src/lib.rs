//! Homeflight wire format, version 1 (`spec/wire.md`): byte layouts, strict decoding with the limits of
//! §13, and the exact bytes to sign and hash. Sans-IO and without cryptography.

pub mod cbor;
pub mod common;
pub mod control;
pub mod envelope;
mod error;
pub mod holder;
pub mod identity;
pub mod limits;
pub mod pairing;
pub mod push;
pub mod relay;

pub use error::Error;
