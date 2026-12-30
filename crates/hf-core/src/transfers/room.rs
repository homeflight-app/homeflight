//! Who a new or parked transfer has room for: people never fill what the own devices need.

use std::path::Path;

use hf_proto::common::{Id16, PublicKey};

use super::cancel::stored_sender;
use super::{Context, MAX_ACTIVE, Transfers};
use crate::parked;

/// The most unfinished transfers in a directory when a person adds one.
const MAX_THEIRS: usize = 8;

/// The most unfinished transfers in all when a person adds one: the rest is for the own devices.
const MAX_PEOPLE: usize = 24;

impl Context<'_> {
    fn is_person(&self, sender: &PublicKey) -> bool {
        self.people.iter().any(|p| p.identity == *sender)
    }

    /// Whether `sender` may leave one more unfinished transfer in `dir`. It counts files and opens
    /// none: a parked head whose envelope expired no longer says who sent it.
    pub(super) fn has_room(&self, sender: &PublicKey, dir: &Path) -> bool {
        let all = self.parked_count();
        if self.is_person(sender) {
            return all < MAX_PEOPLE && parked::count(dir) < MAX_THEIRS;
        }
        all < parked::MAX_PARKED
    }
}

impl Transfers<'_> {
    /// Whether one more of `sender` fits in memory. When full, the one with the oldest progress of a
    /// person is paused for it; for another person, only of one who has more than them.
    pub(super) fn make_room(&mut self, ctx: &Context<'_>, sender: &PublicKey) -> bool {
        if self.active.len() < MAX_ACTIVE {
            return true;
        }
        let senders = || self.active.values().map(|t| t.opener.manifest().sender);
        let held = |who: &PublicKey| senders().filter(|s| s == who).count();
        let mine = if ctx.is_person(sender) {
            held(sender)
        } else {
            0
        };
        let theirs = self.active.values().filter(|t| {
            let who = &t.opener.manifest().sender;
            ctx.is_person(who) && held(who) > mine
        });
        let oldest = theirs.min_by_key(|t| t.last).map(|t| t.tid);
        oldest.is_some_and(|tid| self.active.remove(&tid).is_some())
    }

    /// [`Self::make_room`] for the parked transfer `tid`, whose head is opened only when full.
    pub(super) fn make_room_again(&mut self, ctx: &Context<'_>, tid: &Id16) -> bool {
        self.active.len() < MAX_ACTIVE
            || stored_sender(ctx, tid).is_some_and(|sender| self.make_room(ctx, &sender))
    }
}
