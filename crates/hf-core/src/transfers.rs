//! `transfers`: the transfers in progress, each with its last accepted object and progress limit.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::time::{Duration, Instant};

use hf_crypto::envelope::Opener;
use hf_proto::Error as ProtoError;
use hf_proto::common::{Id16, PublicKey};
use hf_proto::envelope::header::Head;
use hf_proto::envelope::manifest::KIND_NOTE;
use hf_proto::envelope::note::Note;

use crate::error::Error;
use crate::parked;
use crate::partial::Partial;
use crate::permissions::Verdict;
use crate::receive::{finish, open_head, open_stored};
use crate::replies::{Answer, Finished, Received};
use crate::report::Report;
use crate::source::Incoming;

mod ask;
mod begin;
mod cancel;
mod dirs;
mod full;
mod notes;
mod room;
pub mod space;
mod start;
pub(crate) mod waiting;

pub(crate) use ask::{ASK_EVERY, BROKE, REOPENED};
pub use dirs::Context;
use space::BLOCKED;
pub(crate) use space::free;

/// How long a transfer may make no progress before it is parked.
pub const PROGRESS_TIMEOUT: Duration = Duration::from_mins(2);

/// The most transfers that can be in memory at once.
const MAX_ACTIVE: usize = 8;

/// Tries of one chunk before the transfer is aborted.
const CHUNK_TRIES: u32 = 3;

/// A transfer in progress.
pub struct Active<'a> {
    /// The transfer's id.
    pub tid: Id16,
    /// The directory its files land in.
    pub dir: &'a Path,
    /// The opened head.
    pub opener: Opener<'a>,
    /// Where its verified chunks go.
    pub sink: Partial,
    /// How many chunks the manifest names.
    pub chunk_count: u64,
    /// The next chunk expected.
    pub next: u64,
    /// Tries of the next chunk so far.
    pub tries: u32,
    /// The time of its last accepted object.
    pub last: Instant,
    /// Reopened from disk and nothing accepted since: its head gets a `chunk-retry`.
    pub resumed: bool,
    /// When its last `chunk-retry` went out.
    pub asked: Option<Instant>,
    /// How many `chunk-retry` went out for the next chunk in this round.
    pub asks: u8,
}

/// What routing one object did.
pub enum Outcome {
    /// Nothing to report.
    Idle,
    /// A transfer finished: its file names and bytes.
    Done(Vec<String>, u64),
    /// A note arrived; it is in no folder.
    Note {
        /// What is remembered of it.
        finished: Finished,
        /// The note as it arrived, unchecked.
        note: Note,
    },
    /// A head, or a chunk of a parked transfer, was refused: too many transfers are in progress, or
    /// the disk they go to is away.
    Refused,
}

/// The transfers in progress.
#[derive(Default)]
pub struct Transfers<'a> {
    active: HashMap<Id16, Active<'a>>,
    /// Transfers that already finished: their head must not start them again.
    pub(crate) received: Received,
    answers: Vec<Answer>,
    /// The `ack`s for the guardians, sent apart so that they never hold up `answers`.
    copies: Vec<Answer>,
    guardians: &'a [PublicKey],
    acked: HashMap<Id16, Instant>,
    /// Transfers a chunk came for before their head.
    early: VecDeque<Id16>,
    /// The first sends to ask about, and those withdrawn while waiting.
    first: Vec<waiting::FirstSend>,
    withdrawn: Vec<Id16>,
    /// The disk of the inbox was away at the last look.
    disk_away: bool,
    /// The transfers on disk that wait for room, or for a sender that was asked to go on.
    full: HashMap<Id16, full::Full<'a>>,
    /// Where the diagnostics of a finished transfer go, when a shell listens.
    report: Option<&'a dyn Report>,
}

impl<'a> Transfers<'a> {
    /// No transfer in progress, and `received` already finished.
    #[must_use]
    pub fn new(received: Received) -> Self {
        Self {
            received,
            ..Self::default()
        }
    }

    /// Sends the reader's diagnostics to `report`.
    pub fn set_report(&mut self, report: &'a dyn Report) {
        self.report = Some(report);
    }

    /// The answers to send since the last call.
    pub fn take_answers(&mut self) -> Vec<Answer> {
        std::mem::take(&mut self.answers)
    }

    /// The guardians' `ack`s since the last call.
    pub(crate) fn take_copies(&mut self) -> Vec<Answer> {
        std::mem::take(&mut self.copies)
    }

    /// Queues `ack` for every guardian but its sender: any of them may hold the transfer.
    fn tell_guardians(&mut self, ack: &Answer) {
        for &to in self.guardians.iter().filter(|g| **g != ack.to) {
            let reply = ack.reply.clone();
            let pipe = ack.pipe;
            self.copies.push(Answer { to, pipe, reply });
        }
    }

    /// Whether `tid` is a transfer in progress.
    #[must_use]
    pub fn is_active(&self, tid: &Id16) -> bool {
        self.active.contains_key(tid)
    }

    /// The finished transfer `tid`, unless another sender's with its id is in progress.
    pub(crate) fn finished(&self, tid: &Id16) -> Option<&Finished> {
        self.received.get(tid).filter(|_| !self.is_active(tid))
    }

    /// Routes one object: a head starts a transfer, a chunk is verified, anything else is dropped.
    ///
    /// # Errors
    /// `Proto` for a refused head or chunk; `Io` and `Json` for the parked transfer.
    pub fn serve(
        &mut self,
        object: &Incoming,
        ctx: &Context<'a>,
        now: Instant,
    ) -> Result<Outcome, Error> {
        self.guardians = ctx.guardians;
        if object.bytes.is_empty() {
            self.ask_lost(object, now);
            return Ok(Outcome::Idle);
        }
        let outcome = match object.n {
            0 => self.head_object(object, ctx, now),
            _ => self.chunk_object(object, ctx, now),
        };
        match outcome {
            // The disk went while it was written: what came before is there.
            Err(_) if self.leaves(ctx, ctx.dir) => Ok(Outcome::Refused),
            outcome => outcome,
        }
    }

    /// A head: opens it and starts its transfer, ignoring duplicates and refusing one when full.
    fn head_object(
        &mut self,
        object: &Incoming,
        ctx: &Context<'a>,
        now: Instant,
    ) -> Result<Outcome, Error> {
        let head = Head::receive(&object.bytes)?;
        if object.transfer != head.header.transfer_id {
            return Ok(Outcome::Idle);
        }
        let tid = head.header.transfer_id;
        if head.header.chunk_count == 0 && self.withdraw(&object.bytes, ctx) {
            return Ok(Outcome::Idle);
        }
        if let Some(done) = self.finished(&tid) {
            // Another's with the same id is not received. One that no longer opens is a repeat.
            let sender = open_head(&head, ctx).map_or(done.sender, |o| o.manifest().sender);
            if let Some(done) = self.received.from(&sender, &tid) {
                self.ack_again(tid, done.ack(object.pipe), now);
                return Ok(Outcome::Idle);
            }
        }
        if self.active.contains_key(&tid) {
            self.ask_if_missing(&tid, now, object.pipe);
            return Ok(Outcome::Idle);
        }
        if self.waits_for_room(ctx, tid, true) {
            return Ok(Outcome::Refused);
        }
        if ctx.is_parked(&tid) {
            let outcome = self.reopen(ctx, tid, now, object.pipe)?;
            self.ask_if_missing(&tid, now, object.pipe);
            return Ok(outcome.unwrap_or(Outcome::Idle));
        }
        let opener = open_head(&head, ctx)?;
        let dir = match ctx.verdict(opener.manifest()) {
            Verdict::Accept(dir) => dir,
            Verdict::AskFirst => return self.wait(ctx, &opener, object),
            Verdict::Refuse => return Ok(self.refuse(tid, &opener, object.pipe, BLOCKED)),
            Verdict::Drop => return Ok(Outcome::Idle),
        };
        if opener.manifest().kind == KIND_NOTE {
            return self.note(&opener, object.pipe, now);
        }
        if self.leaves(ctx, dir) {
            return Ok(Outcome::Refused);
        }
        if self.declined(ctx, dir, tid, &opener, object.pipe) {
            return Ok(Outcome::Idle);
        }
        let sender = opener.manifest().sender;
        if !ctx.has_room(&sender, dir) || !self.make_room(ctx, &sender) {
            return Ok(Outcome::Refused);
        }
        self.begin(&head, opener, dir, object, now)
    }

    /// Reopens a parked transfer from `<tid>.head`, deleting its files when they do not serve; refused
    /// when there is no room for it in memory.
    fn reopen(
        &mut self,
        ctx: &Context<'a>,
        tid: Id16,
        now: Instant,
        pipe: bool,
    ) -> Result<Option<Outcome>, Error> {
        if !self.make_room_again(ctx, &tid) {
            return Ok(Some(Outcome::Refused));
        }
        let t = open_stored(ctx, &tid, now).inspect_err(|e| ctx.give_up(&tid, e))?;
        if t.next > t.chunk_count {
            return self.complete(tid, t, pipe, now).map(Some);
        }
        self.active.insert(tid, t);
        Ok(None)
    }

    /// One chunk: retries a rejected chunk a bounded number of times, then aborts on failure.
    fn chunk_object(
        &mut self,
        object: &Incoming,
        ctx: &Context<'a>,
        now: Instant,
    ) -> Result<Outcome, Error> {
        if let Some(done) = self.finished(&object.transfer) {
            self.ack_again(object.transfer, done.ack(object.pipe), now);
            return Ok(Outcome::Idle);
        }
        if self.waits_for_room(ctx, object.transfer, false) {
            return Ok(Outcome::Refused);
        }
        if !self.active.contains_key(&object.transfer) {
            if !self.parked_or_early(ctx, object.transfer) {
                return Ok(Outcome::Idle);
            }
            if let Some(outcome) = self.reopen(ctx, object.transfer, now, object.pipe)? {
                return Ok(outcome);
            }
        }
        if self.lets_go(ctx, &object.transfer) {
            return Ok(Outcome::Refused);
        }
        let outcome = {
            let Some(t) = self.active.get_mut(&object.transfer) else {
                return Ok(Outcome::Idle);
            };
            if object.n != t.next {
                self.answers.extend(t.ahead(object, now));
                return Ok(Outcome::Idle);
            }
            match t.opener.chunk(object.n, &object.bytes, &mut t.sink) {
                Ok(()) => {
                    t.tries = 0;
                    t.asks = 0;
                    t.resumed = false;
                    t.next += 1;
                    t.last = now;
                    full::came(&mut self.full, t.dir, &object.transfer);
                    let kept = parked::write_next(t.dir, &object.transfer, t.next - 1);
                    Some(kept.map(|()| t.next > t.chunk_count))
                }
                Err(ProtoError::Rejected) => {
                    t.tries += 1;
                    if t.tries < CHUNK_TRIES {
                        self.answers.push(t.ask(now, object.pipe));
                    }
                    (t.tries >= CHUNK_TRIES).then_some(Err(Error::Proto(ProtoError::Rejected)))
                }
                Err(e) => Some(Err(t.sink.fault(e))),
            }
        };
        match outcome {
            None | Some(Ok(false)) => Ok(Outcome::Idle),
            Some(Ok(true)) => {
                let Some(t) = self.active.remove(&object.transfer) else {
                    return Ok(Outcome::Idle);
                };
                self.complete(object.transfer, t, object.pipe, now)
            }
            Some(Err(e)) => {
                self.cut(ctx, &object.transfer, &e, object.pipe, now);
                Err(e)
            }
        }
    }

    /// Remembers a finished transfer and queues its `ack`; none, and `false`, when it cannot be written down.
    fn remember(&mut self, done: &Finished, pipe: bool, now: Instant) -> bool {
        match self.received.add(done.clone()) {
            Ok(()) => {
                self.acked.insert(done.transfer, now);
                let ack = done.ack(pipe);
                self.tell_guardians(&ack);
                self.answers.push(ack);
                true
            }
            Err(e) => {
                if let Some(report) = self.report {
                    report.say(&format!("cannot write received.json, no ack sent: {e}"));
                }
                false
            }
        }
    }

    /// Finishes a transfer, remembers it and queues its `ack`. Its head stays while it cannot be written down:
    /// the next start ends it again, and what comes twice is not saved twice.
    fn complete(
        &mut self,
        tid: Id16,
        t: Active<'_>,
        pipe: bool,
        now: Instant,
    ) -> Result<Outcome, Error> {
        let dir = t.dir;
        let marked = t.sink.mark();
        let result = finish(t);
        let told = match &result {
            Ok((_, _, done)) => self.remember(done, pipe, now),
            Err(_) => true,
        };
        if told {
            parked::delete_finished(dir, &tid, &result);
        }
        let (names, bytes, _) = result?;
        if !marked {
            crate::origin_mark::mark_all(dir, &names, self.report);
        }
        Ok(Outcome::Done(names, bytes))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
