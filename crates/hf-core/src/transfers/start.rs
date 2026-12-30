//! The start of a round: what was parked goes on.

use std::time::{Instant, SystemTime};

use super::{Context, MAX_ACTIVE, Outcome, Transfers};
use crate::parked;
use crate::receive::{Started, drop_note, head_is_mine, open_stored, parked_sender};

impl<'a> Transfers<'a> {
    /// Reopens the parked transfers, removing stale ones and reporting complete or dropped ones.
    pub fn start(&mut self, ctx: &Context<'a>, now: Instant, wall: SystemTime) -> Started {
        for dir in ctx.dirs() {
            let _ = parked::remove_stale(dir, wall);
        }
        self.guardians = ctx.guardians;
        self.disk_away = ctx.away(ctx.dir);
        let mut started = Started::default();
        for tid in ctx.dirs().flat_map(parked::list) {
            if self.active.len() >= MAX_ACTIVE {
                break;
            }
            if self.active.contains_key(&tid) {
                continue;
            }
            let received = match parked_sender(ctx, &tid) {
                Some(sender) => self.received.from(&sender, &tid),
                None => self.received.get(&tid),
            };
            if received.is_some() {
                // The only trace of it, until it is written down.
                if self.received.settle().is_ok() && head_is_mine(ctx, &tid) {
                    ctx.delete_parked(&tid);
                    started.dropped.push(drop_note(&tid, "already received"));
                }
                continue;
            }
            match open_stored(ctx, &tid, now) {
                Ok(t) if t.next > t.chunk_count => match self.complete(tid, t, false, now) {
                    Ok(Outcome::Done(names, bytes)) => started.completed.push((names, bytes)),
                    Ok(_) => {}
                    Err(e) => started.dropped.push(drop_note(&tid, e)),
                },
                Ok(t) if !Self::fits(ctx, &t) => self.set_full(&t, false, now),
                Ok(t) => {
                    // The loop asks for the next chunk. One whose sender waits to be asked is asked again.
                    if parked::is_full(t.dir, &tid) {
                        self.look_at(&t, false, true, now);
                    }
                    self.active.insert(tid, t);
                }
                Err(e) if head_is_mine(ctx, &tid) => {
                    ctx.give_up(&tid, &e);
                    started.dropped.push(drop_note(&tid, e));
                }
                Err(_) => {}
            }
        }
        self.resume_accepted(ctx, now, &mut started);
        started
    }
}
