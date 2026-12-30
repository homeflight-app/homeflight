//! Homeflight cryptography (`spec/wire.md` §1, §2.3 to §2.5, §14): keys, signatures, BLAKE3 derivations
//! and MACs, the identifiers derived from keys, and the verification that turns every `Signed<T>` of
//! `hf-proto` into a `Verified<T>`.
//!
//! Verification always checks the bytes received (`Signed::signed_bytes`), never a re-encoding.

pub mod envelope;
pub mod ids;
pub mod kdf;
pub mod keys;
pub mod pairing;
pub mod pow;
pub mod prekey_box;
pub mod prekeys;
pub mod push;
pub mod random;
pub mod sign;
pub mod tags;
pub mod verify;

pub use hf_proto::Error;
