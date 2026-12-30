//! BLAKE3 hashes, key derivation and MACs (wire.md §2.3 rule 5, §2.4, §14). A MAC is a [`Tag`], whose
//! only equality is constant-time (§2.4 rule 2).
//!
//! ```compile_fail,E0599
//! let key = hf_crypto::kdf::MacKey::derive("context", &[1; 32]);
//! let _copy = key.clone();
//! ```

use hf_proto::common::{Hash32, Signable, Signed};
use subtle::ConstantTimeEq;
use zeroize::Zeroize;

/// Context of the device id (§3.1).
pub const DEVICE_ID: &str = "homeflight 2026-12-13 device id";
/// Context of the mailbox id (§8.1).
pub const MAILBOX_ID: &str = hf_proto::relay::MAILBOX_ID_CONTEXT;
/// Context of the relay token (§8.2).
pub const RELAY_TOKEN: &str = hf_proto::relay::RELAY_TOKEN_CONTEXT;
/// Context of the send token hash (§8.2).
pub const SEND_TOKEN_HASH: &str = hf_proto::relay::TOKEN_HASH_CONTEXT;
/// Context of the sender tag key (§4.2).
pub const SENDER_TAG: &str = "homeflight 2026-12-13 sender tag";
// The context "homeflight 2026-12-13 direct mac" is reserved: never use it for another purpose.
/// Context of the Noise psk of code pairing (§9.3).
pub const PAIR_PSK: &str = hf_proto::pairing::PSK_CONTEXT;
/// Context of the confirmation emojis (§9.6).
pub const PAIR_EMOJI: &str = hf_proto::pairing::EMOJI_CONTEXT;
/// Context of the reply to a card query that carries a fresh prekey.
pub const PREKEY_REPLY: &str = "homeflight 2026-12-16 prekey reply";

/// BLAKE3 `derive_key(context, key_material)`, 32 bytes.
#[must_use]
pub fn derive(context: &str, key_material: &[u8]) -> [u8; 32] {
    blake3::derive_key(context, key_material)
}

/// Plain BLAKE3-256.
#[must_use]
pub fn hash(bytes: &[u8]) -> Hash32 {
    *blake3::hash(bytes).as_bytes()
}

/// The hash of a signed structure: `BLAKE3-256(body || sig)`, from the body as received (§2.3 rule 5).
#[must_use]
pub fn signed_hash<T: Signable>(signed: &Signed<T>) -> Hash32 {
    hash(&signed.hash_input())
}

/// A 32-byte MAC key, zeroized on drop.
pub struct MacKey([u8; 32]);

impl Drop for MacKey {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl MacKey {
    /// `derive_key(context, key_material)` as a MAC key (§2.4 rule 2).
    #[must_use]
    pub fn derive(context: &str, key_material: &[u8]) -> Self {
        let mut key = MacKey([0; 32]);
        // Written in place; the first 32 bytes of the XOF are `derive_key`'s output.
        blake3::Hasher::new_derive_key(context)
            .update(key_material)
            .finalize_xof()
            .fill(&mut key.0);
        key
    }

    /// The key bytes, for this crate's tests only.
    #[cfg(feature = "test-util")]
    #[doc(hidden)]
    #[must_use]
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

/// BLAKE3 `keyed_hash(key, message)`.
#[must_use]
pub fn mac(key: &MacKey, message: &[u8]) -> Tag {
    Tag(*blake3::keyed_hash(&key.0, message).as_bytes())
}

/// A 32-byte MAC or tag. Its only equality is constant-time (§2.4 rule 2), and it does not deref to its
/// bytes: compare a received value by wrapping it with [`Tag::from_bytes`].
#[derive(Debug, Clone, Copy)]
pub struct Tag([u8; 32]);

impl Tag {
    /// A received tag.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Tag(bytes)
    }

    /// The bytes, to send.
    #[must_use]
    pub const fn to_bytes(&self) -> [u8; 32] {
        self.0
    }
}

impl PartialEq for Tag {
    fn eq(&self, other: &Self) -> bool {
        self.0.ct_eq(&other.0).into()
    }
}

impl Eq for Tag {}

impl core::fmt::Debug for MacKey {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("MacKey(..)")
    }
}
