//! The prekeys of one device (wire.md §3.2): when to create the next one, when to delete a private key,
//! and the wait a sender may use with a given one.
//!
//! Sans-IO: the caller creates the `age::pq` key itself and stores it under the `created` this module
//! names; nothing here reads the clock or touches a key.

use hf_proto::limits::{MAX_WAIT, PREKEY_AGE_MAX};

/// Age at which a device creates its next prekey (§3.2 rule 1): one every 7 days.
const ROTATE: u64 = 7 * 24 * 3600;

/// The `created` times of the prekeys whose private keys a device keeps, ascending.
///
/// The caller rotates before it deletes, so the newest prekey is never 14 days old and at least one
/// private key is kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prekeys {
    created: Vec<u64>,
}

impl Prekeys {
    /// A device whose only prekey was created at `created`.
    #[must_use]
    pub fn new(created: u64) -> Self {
        Prekeys {
            created: vec![created],
        }
    }

    /// A device whose prekeys were created at `created`, sorted ascending.
    #[must_use]
    pub fn from_created(mut created: Vec<u64>) -> Self {
        created.sort_unstable();
        Prekeys { created }
    }

    /// The `created` of the newest prekey: the one the card carries as key 8 and envelope headers name as
    /// key 4. `None` only after every private key was deleted.
    #[must_use]
    pub fn current(&self) -> Option<u64> {
        self.created.last().copied()
    }

    /// The `created` of the prekey to create at `now`, recorded, or `None` when the newest is younger than
    /// 7 days (§3.2 rule 1). The caller creates its key and stores it under exactly that `created`, which
    /// the device never used, so two prekeys never share one.
    pub fn rotate(&mut self, now: u64) -> Option<u64> {
        if self
            .current()
            .is_some_and(|newest| now < newest.saturating_add(ROTATE))
        {
            return None;
        }
        self.created.push(now);
        Some(now)
    }

    /// What a sender may do with a prekey created at `created` when it seals at `now` and wants to wait
    /// `wait` (at most 7 days): that wait, or the time left before the prekey's 14th day when the prekey's
    /// age plus the wait is more than 14 days, or `None` once the prekey is 14 days old (§3.2 rule 1, §4.6
    /// step 6).
    ///
    /// `None` never means "seal anyway": the sender asks for the recipient's fresh card instead, a guardian
    /// PC of the recipient keeping one (§5.2 rule 6), and a delivery to a deleted prekey is answered with a
    /// `resend-request` (§4.7).
    ///
    /// It takes no `self` because the prekey is the recipient's, taken from its card; the sender passes the
    /// `created` it read there.
    #[must_use]
    pub fn for_sender(now: u64, created: u64, wait: u64) -> Option<u64> {
        let left = created.saturating_add(PREKEY_AGE_MAX).saturating_sub(now);
        if left == 0 {
            return None;
        }
        let age = now.saturating_sub(created);
        Some(if age.saturating_add(wait) <= PREKEY_AGE_MAX {
            wait.min(MAX_WAIT)
        } else {
            left
        })
    }

    /// Deletes the private keys of the prekeys created 14 days or more before `now` (§3.2 rule 1) and
    /// returns their `created` times, ascending. Keeps every prekey younger than 14 days, so that an
    /// envelope sealed to an older but still valid prekey can still be opened (rule 2).
    pub fn delete_expired(&mut self, now: u64) -> Vec<u64> {
        let expiry = |created: u64| now >= created.saturating_add(PREKEY_AGE_MAX);
        let (gone, kept): (Vec<u64>, Vec<u64>) =
            self.created.iter().copied().partition(|&c| expiry(c));
        self.created = kept;
        gone
    }
}
