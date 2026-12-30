//! A disk that fills up while a transfer comes: what came is kept, its sender is told why it stopped, and
//! it is asked to go on once there is room: again and again, less and less often, until something comes.

use std::collections::HashMap;
use std::io::{self, ErrorKind};
use std::path::Path;
use std::time::{Duration, Instant};

use hf_proto::common::{Id16, PublicKey};
use hf_proto::limits::CHUNK_SIZE;

use super::space::{MARGIN, NO_SPACE};
use super::{Active, Context, REOPENED, Transfers};
use crate::control::Reply;
use crate::error::Error;
use crate::parked::{self, KEPT_FULL};
use crate::replies::Answer;

/// How long until the room is looked at, or its sender asked, again: at first, and at most.
const EVERY: Duration = Duration::from_mins(1);
const EVERY_MAX: Duration = Duration::from_hours(1);

/// A transfer that the disk had no room for, or that was left half done by the round before.
pub(super) struct Full<'a> {
    from: PublicKey,
    pipe: bool,
    dir: &'a Path,
    /// The bytes still to come.
    left: u64,
    every: Duration,
    /// When it is looked at again.
    next: Instant,
    /// There was room at the last look: its sender was asked to go on, and what comes is taken.
    asked: bool,
    /// When it is given up: its sender keeps nothing of it any more.
    until: Instant,
}

/// Whether `e` says that there is no room, on the disk or for this user.
fn is_full(e: &io::Error) -> bool {
    matches!(e.kind(), ErrorKind::StorageFull | ErrorKind::QuotaExceeded)
}

/// The bytes of `t` still to come.
fn left(t: &Active<'_>) -> u64 {
    let size = t.opener.manifest().padded_size.unwrap_or(0);
    size.saturating_sub((t.next - 1) * CHUNK_SIZE)
}

/// More of `tid` came into `dir`: it does not wait for room any more.
pub(super) fn came(full: &mut HashMap<Id16, Full<'_>>, dir: &Path, tid: &Id16) {
    if full.remove(tid).is_some() {
        parked::set_full(dir, tid, false);
    }
}

impl<'a> Transfers<'a> {
    /// Ends the transfer in progress `tid`, whose chunk could not be kept. What came before it is good and
    /// stays when it is the disk that failed.
    pub(super) fn cut(
        &mut self,
        ctx: &Context<'a>,
        tid: &Id16,
        e: &Error,
        pipe: bool,
        now: Instant,
    ) {
        let t = self.active.remove(tid);
        match (e, t) {
            (Error::Io(e), Some(t)) if is_full(e) => self.set_full(&t, pipe, now),
            (Error::Io(_), _) => {}
            _ => ctx.delete_parked(tid),
        }
    }

    /// Whether what is to come of `t`, just reopened, has room.
    pub(super) fn fits(ctx: &Context<'a>, t: &Active<'a>) -> bool {
        left(t).saturating_add(MARGIN) <= (ctx.free)(t.dir)
    }

    /// Leaves `t` on disk until there is room, and tells its sender.
    pub(super) fn set_full(&mut self, t: &Active<'a>, pipe: bool, now: Instant) {
        parked::set_full(t.dir, &t.tid, true);
        self.look_at(t, pipe, false, now);
        self.answers
            .extend(self.full.get(&t.tid).map(|f| f.decline(t.tid)));
    }

    /// Has the sender of `t`, whose next chunk it is `asked` for, asked again if nothing comes, or `t` looked
    /// at again for room.
    pub(super) fn look_at(&mut self, t: &Active<'a>, pipe: bool, asked: bool, now: Instant) {
        let every = self.full.get(&t.tid).map_or(EVERY, |f| f.every);
        let full = Full {
            from: t.opener.manifest().sender,
            pipe,
            dir: t.dir,
            left: left(t),
            every,
            next: now + every,
            asked,
            until: now + KEPT_FULL,
        };
        self.full.insert(t.tid, full);
    }

    /// Whether `tid` waits for room. When its sender starts over, with the `head`, the room is looked at, and
    /// it is told again if there is none.
    pub(super) fn waits_for_room(&mut self, ctx: &Context<'a>, tid: Id16, head: bool) -> bool {
        let Some(full) = self.full.get_mut(&tid).filter(|f| !f.asked) else {
            return false;
        };
        if head {
            full.asked = full.has_room(ctx);
            if !full.asked {
                self.answers.push(full.decline(tid));
            }
        }
        !full.asked
    }

    /// When some transfer is to be looked at.
    pub(crate) fn next_look(&self) -> Option<Instant> {
        self.full.values().map(|f| f.next).min()
    }

    /// Asks the senders of the transfers that have room now for the next chunk, less and less often while
    /// none comes. Nothing is opened: that reads all of what came.
    pub(crate) fn look_for_room(&mut self, ctx: &Context<'a>, now: Instant) {
        self.full.retain(|_, f| now < f.until);
        let mut away = None;
        for (tid, full) in self.full.iter_mut().filter(|(_, f)| f.next <= now) {
            full.next = now + full.every;
            if ctx.away(full.dir) {
                away = Some(full.dir);
            }
            // Its files may be on a disk that comes back.
            if ctx.away(full.dir) || self.active.contains_key(tid) {
                continue;
            }
            if !ctx.is_parked(tid) {
                full.every = (full.every * 2).min(EVERY_MAX);
                continue;
            }
            full.asked = full.has_room(ctx);
            if let (true, Ok(Some(done))) = (full.asked, parked::read_next(full.dir, tid)) {
                full.every = (full.every * 2).min(EVERY_MAX);
                full.next = now + full.every;
                self.answers.push(full.ask(*tid, done + 1));
            }
        }
        if let Some(dir) = away {
            self.leaves(ctx, dir);
        }
    }
}

impl Full<'_> {
    fn has_room(&self, ctx: &Context<'_>) -> bool {
        self.left.saturating_add(MARGIN) <= (ctx.free)(self.dir)
    }

    fn ask(&self, transfer: Id16, next: u64) -> Answer {
        Answer {
            to: self.from,
            pipe: self.pipe,
            reply: Reply::Retry {
                transfer,
                chunks: vec![next],
                attempt: REOPENED,
            },
        }
    }

    fn decline(&self, transfer: Id16) -> Answer {
        Answer {
            to: self.from,
            pipe: self.pipe,
            reply: Reply::Decline {
                transfer,
                reason: NO_SPACE,
            },
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
