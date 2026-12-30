//! An accepted head of files: parked where it lands, and its transfer started.

use std::path::Path;
use std::time::Instant;

use hf_crypto::envelope::Opener;
use hf_proto::common::{Id16, PublicKey};
use hf_proto::envelope::header::Head;

use super::{Active, Context, Outcome, PROGRESS_TIMEOUT, Transfers};
use crate::error::Error;
use crate::parked;
use crate::partial::Partial;
use crate::receive::names_of;
use crate::source::Incoming;

impl<'a> Transfers<'a> {
    /// Parks an accepted head of files in `dir` and starts its transfer.
    pub(super) fn begin(
        &mut self,
        head: &Head,
        opener: Opener<'a>,
        dir: &'a Path,
        object: &Incoming,
        now: Instant,
    ) -> Result<Outcome, Error> {
        let tid = head.header.transfer_id;
        parked::delete(dir, &tid);
        std::fs::create_dir_all(dir)?;
        let sink = Partial::new(dir, tid, names_of(&opener))?;
        if let Err(e) = parked::create(dir, &tid, &object.bytes) {
            drop(sink);
            parked::delete(dir, &tid);
            return Err(e);
        }
        let mut active = Active {
            tid,
            dir,
            opener,
            sink,
            chunk_count: head.header.chunk_count,
            next: 1,
            tries: 0,
            last: now,
            resumed: false,
            asked: None,
            asks: 0,
        };
        if active.chunk_count == 0 {
            return self.complete(tid, active, object.pipe, now);
        }
        self.ask_if_early(&mut active, now, object.pipe);
        self.active.insert(tid, active);
        Ok(Outcome::Idle)
    }

    /// The object the transfer in progress `tid` expects, and who sends it.
    pub(crate) fn expects(&self, tid: &Id16) -> Option<(u64, PublicKey)> {
        let t = self.active.get(tid)?;
        Some((t.next, t.opener.manifest().sender))
    }

    /// When the transfer closest to its progress limit reaches it.
    #[must_use]
    pub fn next_deadline(&self) -> Option<Instant> {
        let deadlines = self.active.values().map(|t| t.last + PROGRESS_TIMEOUT);
        deadlines.min()
    }

    /// Whether the disk of `dir` is away. Every transfer on it is then let go: what came of them is
    /// there, and the files they hold open are not those of the disk that comes back.
    pub(super) fn leaves(&mut self, ctx: &Context<'_>, dir: &Path) -> bool {
        let away = ctx.away(dir);
        if away {
            self.disk_away = true;
            self.active.retain(|_, t| !ctx.away(t.dir));
        }
        away
    }

    /// Lets the transfer in progress `tid` go when its disk is away; whether it did.
    pub(super) fn lets_go(&mut self, ctx: &Context<'_>, tid: &Id16) -> bool {
        let dir = self.active.get(tid).map(|t| t.dir);
        dir.is_some_and(|dir| self.leaves(ctx, dir))
    }

    /// Whether the disk of the inbox was away at the last look: nobody tells when it is back.
    pub(crate) fn disk_away(&self) -> bool {
        self.disk_away
    }

    /// Whether the disk came back since the last look.
    pub(crate) fn disk_back(&mut self, ctx: &Context<'_>) -> bool {
        let back = self.disk_away && !ctx.away(ctx.dir);
        self.disk_away &= !back;
        back
    }
}
