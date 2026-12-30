//! When a device may register relation tokens, hold, answer queries and mint wake tokens (§3.5 rule 6,
//! §11.2 rules 4 and 6).

use hf_proto::limits::{
    CLOCK_SKEW_MANIFEST, PUSH_REGISTRATION_MAX_VALID, RELATION_WAKE_TOKEN_LIFE,
    SELF_WAKE_TOKEN_LIFE,
};

/// How long a desktop waits after a start or a reconnection for its own devices' heads and tombstones
/// before it serves person relations (§3.5 rule 6, threat model R13).
pub const STARTUP_COMPARE: u64 = 60;

/// Whether `issued` is more than 48 h after `now`: a wrong clock said it.
fn too_far_ahead(issued: u64, now: u64) -> bool {
    issued > now.saturating_add(CLOCK_SKEW_MANIFEST)
}

/// Whether a list issued at `new` replaces the one held, of `held`: a later one does, and one held that is more
/// than 48 h ahead yields to any other. A relay that repeats an old list then wins until the next: accepted.
#[must_use]
pub fn replaces(new: u64, held: u64, now: u64) -> bool {
    new > held || new != held && too_far_ahead(held, now)
}

/// The decisions on tokens of one device, given the time.
#[derive(Debug, Clone)]
pub struct TokenPolicy {
    desktop: bool,
    /// Person relations are served from this time on.
    gate: u64,
    /// The newest `push-registration` from the phone: `issued` and `valid until`.
    push: Option<(u64, u64)>,
}

impl TokenPolicy {
    /// A desktop that started at `now`: it serves person relations once its own devices answered, or
    /// [`STARTUP_COMPARE`] seconds later.
    #[must_use]
    pub fn desktop(now: u64) -> Self {
        TokenPolicy {
            desktop: true,
            gate: now.saturating_add(STARTUP_COMPARE),
            push: None,
        }
    }

    /// A phone: it mints its own wake tokens and does not wait at start.
    #[must_use]
    pub fn phone() -> Self {
        TokenPolicy {
            desktop: false,
            gate: 0,
            push: None,
        }
    }

    /// The desktop reconnected to the network at `now`: it compares again before serving.
    pub fn reconnected(&mut self, now: u64) {
        if self.desktop {
            self.gate = now.saturating_add(STARTUP_COMPARE);
        }
    }

    /// The comparison is over at `now`. The core calls this only once every online own device
    /// answered the comparison, never before.
    pub fn compared(&mut self, now: u64) {
        self.gate = self.gate.min(now);
    }

    /// Whether the start-up comparison is over at `now`.
    #[must_use]
    pub fn ready(&self, now: u64) -> bool {
        now >= self.gate
    }

    /// Whether at `now` the device may register the token of a relation, hold for it or answer its
    /// queries: the comparison is over and the relation is not tombstoned.
    #[must_use]
    pub fn may_use(&self, now: u64, active: bool) -> bool {
        self.ready(now) && active
    }

    /// Keeps a `push-registration` from the phone if it is the newest and was not `issued` more than
    /// 48 h after `now`; its `valid until` counts at most 7 days after `issued`. Returns whether it
    /// was kept.
    pub fn push_registration(&mut self, now: u64, issued: u64, valid_until: u64) -> bool {
        if too_far_ahead(issued, now) || self.push.is_some_and(|(held, _)| issued <= held) {
            return false;
        }
        let until = valid_until.min(issued.saturating_add(PUSH_REGISTRATION_MAX_VALID));
        self.push = Some((issued, until));
        true
    }

    /// The `expires` of a relation wake token minted at `now` while `active` (one day), or `None` when
    /// none may be minted: before the comparison, for a tombstoned relation, or on a desktop without an
    /// unexpired `push-registration`.
    #[must_use]
    pub fn wake_token_expires(&self, now: u64, active: bool) -> Option<u64> {
        let registered = !self.desktop || self.push.is_some_and(|(_, until)| now < until);
        (self.may_use(now, active) && registered)
            .then(|| now.saturating_add(RELATION_WAKE_TOKEN_LIFE))
    }

    /// The `expires` of a self wake token for a watch that ends at `watch_expires`: the watch's life, at
    /// most 7 days. Desktops never mint self tokens, nor does a phone for a watch already over.
    #[must_use]
    pub fn self_token_expires(&self, now: u64, watch_expires: u64) -> Option<u64> {
        let longest = now.saturating_add(SELF_WAKE_TOKEN_LIFE);
        (!self.desktop && watch_expires > now).then(|| watch_expires.min(longest))
    }
}
