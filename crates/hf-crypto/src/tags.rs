//! MACs keyed from send tokens: the sender tag (wire.md §4.2, §3.4). It returns a [`Tag`], whose `==` is
//! constant-time.

use hf_proto::common::{Id16, SendToken};

use crate::kdf::{self, MacKey, SENDER_TAG, Tag};

/// `keyed_hash(derive_key("… sender tag", send_token), transfer_id)` (§4.2).
#[must_use]
pub fn sender_tag(send_token: &SendToken, transfer_id: &Id16) -> Tag {
    kdf::mac(&MacKey::derive(SENDER_TAG, send_token), transfer_id)
}
