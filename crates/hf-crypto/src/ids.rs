//! Identifiers and tokens derived from keys (wire.md §3.1, §8.1, §8.2, §9.4).

use hf_proto::common::{Hash32, Id16, PublicKey, SendToken};

use crate::kdf::{self, DEVICE_ID, MAILBOX_ID, RELAY_TOKEN, SEND_TOKEN_HASH};

fn prefix16(full: &[u8; 32]) -> Id16 {
    let mut id = [0; 16];
    id.copy_from_slice(&full[..16]);
    id
}

/// `device-id = derive_key("… device id", identity_pk)[0..16]` (§3.1).
#[must_use]
pub fn device_id(identity: &PublicKey) -> Id16 {
    prefix16(&kdf::derive(DEVICE_ID, identity))
}

/// `mailbox-id = derive_key("… mailbox id", mailbox_pk)[0..16]` (§8.1 rule 2).
#[must_use]
pub fn mailbox_id(mailbox_key: &PublicKey) -> Id16 {
    prefix16(&kdf::derive(MAILBOX_ID, mailbox_key))
}

/// `relay-token = derive_key("… relay token", token)`: what a sender shows in `HF-Token` (§8.2 rule 2).
#[must_use]
pub fn relay_token(send_token: &SendToken) -> [u8; 32] {
    kdf::derive(RELAY_TOKEN, send_token)
}

/// `token-hash = derive_key("… send token hash", relay-token)`: what the receiver registers (§8.2 rule 2).
#[must_use]
pub fn token_hash(relay_token: &[u8; 32]) -> Hash32 {
    kdf::derive(SEND_TOKEN_HASH, relay_token)
}
