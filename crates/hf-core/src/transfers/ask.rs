//! Asking the sender for the next chunk: once for a transfer just reopened or whose chunk came
//! before its head, and again for a chunk that arrived ahead.

use std::time::{Duration, Instant};

use hf_proto::common::Id16;

use super::{Active, CHUNK_TRIES, Context, Transfers};
use crate::control::Reply;
use crate::os_transfer::{is_staged, stage};
use crate::replies::Answer;
use crate::source::Incoming;

/// The least time between two `chunk-retry` of a transfer for a chunk that arrived ahead.
pub(crate) const ASK_EVERY: Duration = Duration::from_secs(2);

/// The asks of a round after which a chunk that broke is left to the sender: it gives up on a chunk
/// asked for a fourth time.
const MAX_ASKS: u8 = 3;

/// How far ahead of the next chunk one is kept, so also the most kept of a transfer.
const KEPT_AHEAD: u64 = 16;

/// The `attempt` of the `chunk-retry` a reopened head brings: nothing broke. A chunk's own attempts are
/// 1 and 2, as the third failure ends the transfer.
pub(crate) const REOPENED: u64 = 3;

/// The `attempt` that only a chunk which broke for the second time brings: the first may be a chunk that
/// broke or one that had not come.
pub(crate) const BROKE: u64 = CHUNK_TRIES as u64 - 1;

/// The most transfers remembered for a chunk that came before their head.
const MAX_EARLY: usize = 32;

impl Active<'_> {
    /// A `chunk-retry` naming the chunk expected next.
    pub(super) fn ask(&mut self, now: Instant, pipe: bool) -> Answer {
        self.asked = Some(now);
        self.asks = self.asks.saturating_add(1);
        Answer {
            to: self.opener.manifest().sender,
            pipe,
            reply: Reply::Retry {
                transfer: self.tid,
                chunks: vec![self.next],
                attempt: u64::from(self.tries.clamp(1, CHUNK_TRIES - 1)),
            },
        }
    }

    /// Whether the next chunk is still to come: not when it waits on disk for its turn.
    fn lacks_next(&self) -> bool {
        !is_staged(self.dir, self.tid, self.next)
    }

    /// A chunk that is not the next one. One that came early by the pipe is kept until its turn. The
    /// next one is asked for, at most [`MAX_ASKS`] times when this one was kept: it may be on its way.
    pub(super) fn ahead(&mut self, object: &Incoming, now: Instant) -> Option<Answer> {
        if object.n < self.next {
            return None;
        }
        let kept = self.keep(object, now);
        let quiet = |at: Instant| now.saturating_duration_since(at) < ASK_EVERY;
        let ask =
            !self.asked.is_some_and(quiet) && self.lacks_next() && !(kept && self.asks >= MAX_ASKS);
        ask.then(|| self.ask(now, object.pipe))
    }

    /// Whether the early chunk `object` is on disk now, or was already. It takes no more room than was
    /// checked for the transfer: it leaves the staging folder before it is written to its files.
    fn keep(&mut self, object: &Incoming, now: Instant) -> bool {
        if !object.pipe || object.n > self.next + KEPT_AHEAD {
            return false;
        }
        if is_staged(self.dir, self.tid, object.n) {
            return true;
        }
        let kept = self.opener.matches(object.n, &object.bytes)
            && stage(self.dir, self.tid, object.n, &object.bytes).is_ok();
        if kept {
            self.last = now;
        }
        kept
    }
}

impl Transfers<'_> {
    /// Asks for the next chunk of a transfer whose chunk did not come whole.
    pub(super) fn ask_lost(&mut self, object: &Incoming, now: Instant) {
        if let Some(t) = self.active.get_mut(&object.transfer)
            && object.n >= t.next
            && t.asks < MAX_ASKS
            && t.lacks_next()
        {
            self.answers.push(t.ask(now, object.pipe));
        }
    }

    /// Asks once for the next chunk of every transfer left half done, but those `held`.
    pub(crate) fn ask_half_done(&mut self, now: Instant, held: impl Fn(&Id16) -> bool) {
        let half_done = self.active.values_mut().filter(|t| !held(&t.tid));
        for t in half_done.filter(|t| t.lacks_next()) {
            self.answers.push(t.ask(now, false));
        }
    }

    pub(super) fn ack_again(&mut self, tid: Id16, answer: Answer, now: Instant) {
        // Told that it arrived, its sender forgets it: this device must not.
        if self.received.settle().is_err() {
            return;
        }
        self.acked
            .retain(|_, at| now.saturating_duration_since(*at) < ASK_EVERY);
        if let std::collections::hash_map::Entry::Vacant(e) = self.acked.entry(tid) {
            e.insert(now);
            self.tell_guardians(&answer);
            self.answers.push(answer);
        }
    }

    /// Whether `tid` has a parked head; if not, remembers that a chunk of it came first.
    pub(super) fn parked_or_early(&mut self, ctx: &Context<'_>, tid: Id16) -> bool {
        let parked = ctx.is_parked(&tid);
        if parked || self.early.contains(&tid) {
            return parked;
        }
        if self.early.len() >= MAX_EARLY {
            self.early.pop_front();
        }
        self.early.push_back(tid);
        false
    }

    /// Asks for the first chunk of a new transfer when one of its chunks came before its head.
    pub(super) fn ask_if_early(&mut self, t: &mut Active<'_>, now: Instant, pipe: bool) {
        if let Some(i) = self.early.iter().position(|id| *id == t.tid) {
            self.early.remove(i);
            self.answers.push(t.ask(now, pipe));
        }
    }

    /// Asks for the next chunk of a transfer when its head arrives: of one just reopened, or of one that
    /// has taken nothing for a while. A connection that is lost takes along what was not read from it, and
    /// its sender, told that it arrived, sends the head alone. What the relay keeps is not lost, only slow.
    pub(super) fn ask_if_missing(&mut self, tid: &Id16, now: Instant, pipe: bool) {
        let Some(t) = self.active.get_mut(tid) else {
            return;
        };
        let long_ago = |at: Instant| now.saturating_duration_since(at) >= ASK_EVERY;
        let lost = !pipe && t.asks < MAX_ASKS && long_ago(t.asked.unwrap_or(t.last).max(t.last));
        if (std::mem::take(&mut t.resumed) || lost) && t.lacks_next() {
            let mut answer = t.ask(now, pipe);
            if let Reply::Retry { attempt, .. } = &mut answer.reply {
                *attempt = REOPENED;
            }
            self.answers.push(answer);
        }
    }
}
