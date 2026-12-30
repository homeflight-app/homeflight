//! A person relation as another of the user's devices shares it (wire.md §3.5 rule 4).

use core::fmt;
use std::collections::BTreeMap;
use std::ops::{Deref, DerefMut};

use hf_proto::common::Id16;
use serde::{Deserialize, Serialize};

use super::Secret;

/// What a PC keeps of a relation of its owner's phone. No `Debug` shows any of it.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedRelation {
    /// The own device that shared it, identity hex: only it may change it.
    pub from: String,
    /// The relation id.
    pub relation: Id16,
    /// The person's signed card, hex. Not verified here: whoever uses it must verify it.
    pub card: Secret,
    /// The token the person gave the phone, hex.
    pub token_to_peer: Secret,
    /// The token the phone gave the person, hex.
    pub token_from_peer: Secret,
    /// The folder the person may send to.
    pub grant: Option<SharedGrant>,
    /// `false` is final: the relation ended.
    pub active: bool,
    /// The higher one is the newer.
    pub counter: u64,
    /// The phone's user takes this person's sends without asking. While `false` nothing may be asked of
    /// the person, minted for them or held for them.
    #[serde(default)]
    pub accepted: bool,
    /// When the phone last said it, by this PC's clock; 0 when it was before this was kept.
    #[serde(default)]
    pub heard: u64,
}

/// An entry not heard of for this long is ignored: what a backup brings back ends by itself.
const IGNORED: u64 = 7 * 24 * 3600;

impl SharedRelation {
    /// Whether the phone said it recently enough to be acted on.
    #[must_use]
    pub fn heard_lately(&self, now: u64) -> bool {
        self.heard == 0 || now < self.heard.saturating_add(IGNORED)
    }
}

impl fmt::Debug for SharedRelation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SharedRelation(..)")
    }
}

/// A grant of a shared relation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedGrant {
    /// The folder's id.
    pub folder: Id16,
    /// What its user calls it.
    pub label: String,
}

/// On a phone, by relation id in hex, the counter an own PC acknowledged. No `Debug` shows the ids.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Synced(BTreeMap<String, u64>);

impl fmt::Debug for Synced {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("..")
    }
}

impl Deref for Synced {
    type Target = BTreeMap<String, u64>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for Synced {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}
