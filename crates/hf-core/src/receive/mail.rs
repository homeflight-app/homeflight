//! An object out of the server mailbox: served by the same rules as any other, and then told to the
//! task that pulls what to do with it.

use std::time::Instant;

use hf_proto::common::{Id16, PublicKey};
use hf_proto::envelope::header::Head;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::task::JoinHandle;

use super::{Flow, Shell, end_once, lost, open_head, post, report, report_note, tell_waiting};
use crate::control::{self, Reply};
use crate::error::Error;
use crate::mailbox_route::{Fetched, Step};
use crate::replies::Answer;
use crate::source::Incoming;
use crate::state;
use crate::transfers::{Context, Outcome, Transfers, waiting};

/// The `decline` reason "blocked": what came out of the mailbox does not verify.
const BLOCKED: u64 = 2;

/// Serves one object of the mailbox; `Some` when the round is over.
pub(super) async fn serve<'a>(
    shell: &Shell<'_>,
    active: &mut Transfers<'a>,
    ctx: &Context<'a>,
    fetched: Fetched,
    messages: &mut UnboundedReceiver<String>,
    once: bool,
) -> Option<Flow> {
    // Nothing of an ended relation is written here either.
    if lost(shell) {
        return Some(Flow::Restart);
    }
    let (arrived, answers) = take(shell, active, ctx, fetched);
    if arrived && once {
        return Some(end_once(answers, messages, shell.report).await);
    }
    None
}

/// What one object of the mailbox did: whether a transfer arrived, and the answers on their way.
fn take<'a>(
    shell: &Shell<'_>,
    active: &mut Transfers<'a>,
    ctx: &Context<'a>,
    fetched: Fetched,
) -> (bool, Vec<JoinHandle<()>>) {
    let Fetched {
        object,
        withdrawn_by,
        reply,
    } = fetched;
    let tid = object.transfer;
    if withdrawn_by.is_some() && sender_of(&object, ctx) == withdrawn_by {
        let _ = reply.send(Step::Delete);
        return (false, Vec::new());
    }
    let cancel = control::open_cancel(
        &object.bytes,
        ctx.prekeys,
        &ctx.own,
        ctx.tokens,
        state::now(),
    );
    let from = active.expects(&tid).map(|(_, from)| from);
    let outcome = active.serve(&object, ctx, Instant::now());
    let mut sending = post(shell.core, shell.replier, active);
    tell_waiting(shell, active);
    let room = !matches!(outcome, Ok(Outcome::Refused));
    let (arrived, failed) = told(shell, active, outcome);
    // A full disk says nothing of what the mailbox holds.
    let unfit = matches!(failed, Some(Error::Proto(_)));
    let step = if let Some((from, of)) = cancel {
        Step::Cancel(of, from)
    } else if let Some(done) = active.finished(&tid) {
        Step::Finished(Box::new(done.ack(true)))
    } else if unfit {
        if let Some(to) = from {
            sending.extend(decline(shell, to, tid));
        }
        Step::Delete
    } else if let Some((next, _)) = active.expects(&tid) {
        Step::Next(next)
    } else if failed.is_some() || !room || waits(ctx, &tid) {
        Step::Keep
    } else {
        Step::Delete
    };
    let _ = reply.send(step);
    (arrived, sending)
}

/// Tells of what `outcome` brought: whether something arrived, and why it failed.
pub(super) fn told(
    shell: &Shell<'_>,
    active: &mut Transfers<'_>,
    outcome: Result<Outcome, Error>,
) -> (bool, Option<Error>) {
    match outcome {
        Ok(Outcome::Done(names, bytes)) => {
            for finished in active.received.take_fresh() {
                report(shell, names.clone(), bytes, &finished);
            }
            (true, None)
        }
        Ok(Outcome::Note { finished, note }) => {
            report_note(shell, &finished, note);
            (true, None)
        }
        Ok(Outcome::Refused | Outcome::Idle) => (false, None),
        Err(e) => {
            // What came is kept when it is the disk that failed.
            let what = match e {
                Error::Io(_) => "paused",
                _ => "discarded",
            };
            shell.report.say(&format!("transfer {what}: {e}"));
            (false, Some(e))
        }
    }
}

fn decline(shell: &Shell<'_>, to: PublicKey, transfer: Id16) -> Vec<JoinHandle<()>> {
    let reply = Reply::Decline {
        transfer,
        reason: BLOCKED,
    };
    let answer = Answer {
        to,
        pipe: true,
        reply,
    };
    shell.replier.post(vec![answer])
}

fn waits(ctx: &Context<'_>, tid: &Id16) -> bool {
    let held = waiting::list(ctx.waiting);
    held.iter().any(|e| e.transfer == *tid && !e.refused)
}

fn sender_of(object: &Incoming, ctx: &Context<'_>) -> Option<PublicKey> {
    let head = Head::receive(&object.bytes).ok()?;
    let opener = open_head(&head, ctx).ok()?;
    Some(opener.manifest().sender)
}

#[cfg(test)]
mod tests;
