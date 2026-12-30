//! The invitations by link that wait for their person, as the state keeps them.

use hf_pairing::UsedInvites;
use hf_proto::pairing::Invite;
use serde::{Deserialize, Serialize};

use crate::state::Secret;

/// The most invitations one device keeps at once.
pub(crate) const MAX: usize = 8;

/// An invitation by link, from before its link is shown until it ends.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredInvitation {
    /// The pairing id, so that `pair_cancel` takes it.
    pub id: String,
    /// What the inviter calls the person.
    pub name_hint: Secret,
    /// The link.
    pub link: Secret,
    /// When the link stops working, Unix seconds.
    pub expires: u64,
    /// The id of the folder it grants.
    pub folder: Option<String>,
    /// Whether the link may have left this device; one that did not is dropped at the next start.
    pub shown: bool,
    /// The token of its pair watch, which the inviter's own connection shows so as not to fire it.
    #[serde(default)]
    pub watch: Secret,
}

impl StoredInvitation {
    /// The invite of its link; `None` for a damaged one.
    pub(crate) fn invite(&self) -> Option<Invite> {
        Invite::from_link(&self.link).ok()
    }

    /// Whether its link was used: by its person, or burnt by a cancel.
    pub(crate) fn used(&self, used: &impl UsedInvites) -> bool {
        self.invite()
            .is_none_or(|invite| used.is_used(&invite.nameplate))
    }

    /// Whether it can still be accepted.
    pub(crate) fn live(&self, now: u64, used: &impl UsedInvites) -> bool {
        now < self.expires && !self.used(used)
    }
}
