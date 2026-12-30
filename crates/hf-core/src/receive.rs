//! `receive`: takes a transfer's objects off iroh, or the relay pipe, opens the envelope and writes the files.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant, SystemTime};

use hf_proto::common::Id16;
use hf_proto::envelope::note::Note;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::api::Core;
use crate::control;
use crate::error::Error;
use crate::guardian;
use crate::mailbox_route::{Fetched, Puller};
use crate::os_transfer;
use crate::parked;
use crate::permissions;
use crate::replies::{Finished, Replier};
use crate::report::Report;
use crate::service::links::{Kept, Links};
use crate::source::{Incoming, Source};
use crate::state::{self, Home, State};
use crate::transfers::{Context, Transfers, free};

mod heard;
mod mail;
mod open;
mod record;
mod rest;

use heard::{heard, lost};

pub(crate) use open::{
    finish, head_is_mine, names_of, open_head, open_stored, parked_sender, tokens_of,
};
use record::{announce, ask_half_done, drain, end_once, report, report_note, start, tell_waiting};
pub(crate) use record::{filed, told_before};
use rest::serve_one;

/// How long `--once` waits for its `ack` to go out.
const ACK_OUT: Duration = Duration::from_secs(10);

/// How long `receive` waits at most without an object before checking the prekey's age.
const WAKE: Duration = Duration::from_hours(1);

/// How often it looks whether the disk of the inbox is back.
const LOOK: Duration = Duration::from_secs(2);

/// How often `receive` removes stale parked transfers while it runs.
const STALE_EVERY: Duration = Duration::from_hours(1);

/// How old the newest prekey is when `receive` restarts to rotate it (§3.2 rule 1).
const ROTATE: u64 = 7 * 24 * 3600;

/// What one run of [`serve`] ended with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flow {
    /// `--once` finished its transfer.
    Done,
    /// The newest prekey is 7 days old and no transfer is in progress: start over with the rotated state.
    Restart,
}

/// Runs [`parked::remove_stale`] every `every` while `receive` runs.
pub(crate) fn clean_stale(dir: &Path, last: &mut Instant, every: Duration, now: Instant) {
    if now.saturating_duration_since(*last) < every {
        return;
    }
    *last = now;
    let _ = parked::remove_stale(dir, SystemTime::now());
}

/// [`clean_stale`] in every directory a transfer may be parked in.
fn clean_all(core: &Core, ctx: &Context<'_>, last: &mut Instant) {
    let (due, now) = (*last, Instant::now());
    if now.saturating_duration_since(due) >= STALE_EVERY {
        guardian::expire(core);
        core.expire_waiting();
    }
    for dir in ctx.dirs() {
        *last = due;
        clean_stale(dir, last, STALE_EVERY, now);
    }
}

/// What `start` did with the parked transfers.
#[derive(Default)]
pub struct Started {
    /// The notes that waited for the user and were accepted.
    pub(crate) notes: Vec<(Finished, Note)>,
    /// The transfers that were already complete: their file names and bytes.
    pub completed: Vec<(Vec<String>, u64)>,
    /// The parked transfers dropped, each with its transfer id and why.
    pub dropped: Vec<String>,
}

impl Core {
    /// The state of a new round and how many relations had ended by then.
    async fn prepare(&self, home: &Home) -> Result<(State, u64), Error> {
        // `prepare` may rotate the prekey and save: no other change may run meanwhile.
        let _changes = self.inner.changes.lock().await;
        Ok((home.prepare()?, self.inner.ends.load(Ordering::SeqCst)))
    }

    /// The connections of a round, what comes by them and what answers.
    async fn ways(
        &self,
        state: &State,
        messages: &tokio::sync::mpsc::UnboundedSender<String>,
        last: &mut Option<(Kept, State)>,
    ) -> Result<(Arc<Links>, Source, Replier, Puller), Error> {
        // Listed at once: a tap on its notice may be waiting for it, and connecting may take long.
        drop(self.writing_turn(&self.home().dir).await?);
        #[cfg(feature = "iroh")]
        self.inner.round.send_replace(crate::net::allowed(state));
        // A new endpoint is found by nobody for a while, and what is being sent to the old one is cut.
        let kept = match last.take() {
            Some((kept, old)) => kept.serve(&old, state).await,
            None => None,
        };
        self.expire_waiting();
        self.hold_waiting(&permissions::people(state, &self.inner.options.inbox));
        let (back, moved) = (self.inner.queue.back.clone(), self.inner.moved.clone());
        let (links, source) = Links::open(state, true, back, moved, Some(self), kept).await?;
        let direct = links.iroh().ok_or(Error::Iroh("no endpoint".into()))?;
        let replier = Replier::new(state.clone(), direct, links.relay(), messages.clone());
        let mail = self.puller(state, links.relay(), replier.clone());
        Ok((links, source, replier, mail))
    }
}

/// The line that says `tid` was dropped and why.
pub(crate) fn drop_note(tid: &Id16, why: impl std::fmt::Display) -> String {
    format!("{}: {why}", hex::encode(tid))
}

/// Who is told of what the loop does: the caller's lines, and the shell's events.
struct Shell<'a> {
    core: &'a Core,
    report: &'a dyn Report,
    /// What this round was opened from: the paired devices and the keys that open answers.
    state: &'a State,
    /// Sends what [`heard`] answers by itself.
    replier: &'a Replier,
    /// What comes out of the server mailbox.
    mail: tokio::sync::Mutex<Puller>,
    /// Marked when a pairing or the relay changed since the round was opened.
    changed: watch::Receiver<()>,
    /// How many relations had ended when this round was opened.
    ends: u64,
}

impl Core {
    /// Receives into the inbox: accepts transfers until one completes (or forever, without `once`).
    /// Each finished one is an [`Event::Transfer`](crate::api::Event::Transfer).
    ///
    /// # Errors
    /// `Usage` for the state or the names; `Proto` for a failed `once` transfer; `Iroh`, `Relay` and `Io`.
    pub async fn receive(&self, report: &dyn Report, once: bool) -> Result<(), Error> {
        self.inner.aside.open();
        let (home, dir) = (self.home(), self.inner.options.inbox.as_path());
        let (messages_tx, mut messages_rx) = tokio::sync::mpsc::unbounded_channel();
        let (mut announced, mut last) = (false, None);
        loop {
            let since = self.inner.changed.subscribe();
            let (state, ends) = self.prepare(&home).await?;
            let (prekeys, tokens) = (state::prekey_ring(&state)?, tokens_of(&state));
            let (links, mut source, replier, mail) =
                self.ways(&state, &messages_tx, &mut last).await?;
            let ctx = Context {
                prekeys: &prekeys,
                own: state::device_id_of(&state)?,
                tokens: &tokens,
                dir,
                mount: self.inner.mount.as_deref(),
                folders: &state.folders,
                free: &free,
                guardians: &guardian::guardians_of(&state),
                people: &permissions::people(&state, dir),
                waiting: &self.waiting_dir(),
            };
            if !std::mem::replace(&mut announced, true) {
                announce(report, dir);
            }
            let (_turn, mut active) = self.writing_turn(&home.dir).await?;
            active.set_report(report);
            let shell = Shell {
                core: self,
                report,
                state: &state,
                replier: &replier,
                mail: tokio::sync::Mutex::new(mail),
                changed: since,
                ends,
            };
            self.connected(Arc::clone(&links)).await;
            let serving = serve(
                &mut source,
                active,
                &ctx,
                &replier,
                &shell,
                &mut messages_rx,
                once,
            );
            let result = self.dialling(&links, serving).await;
            drop(links);
            self.disconnected();
            drop(shell);
            drop(replier);
            if matches!(result, Ok(Flow::Restart)) {
                last = source.end().await.map(|kept| (kept, state.clone()));
            } else {
                source.close().await;
                return result.map(drop);
            }
        }
    }
}

/// Routes every object to its transfer and posts the answers; returns after one transfer with `once`,
/// or to restart, when no transfer is in progress, for a 7 days old prekey, a pairing or a new relay.
async fn serve<'a>(
    source: &mut Source,
    mut active: Transfers<'a>,
    ctx: &Context<'a>,
    replier: &Replier,
    shell: &Shell<'_>,
    messages: &mut tokio::sync::mpsc::UnboundedReceiver<String>,
    once: bool,
) -> Result<Flow, Error> {
    let out = shell.report;
    start(shell, &mut active, ctx);
    let sending = post(shell.core, replier, &mut active);
    if once && !sending.is_empty() {
        return Ok(end_once(sending, messages, out).await);
    }
    // From here on nobody waits for an answer: its task is let go, to be freed as soon as it ends.
    // A round starts with what was left half done. After the check above: asking ends no `--once`.
    drop(ask_half_done(shell, &mut active));
    guardian::expire(shell.core);
    let mut stale = Instant::now();
    // Told once of a change, also of one made while an answer was being heard.
    let mut change = shell.changed.clone();
    loop {
        drain(messages, out);
        for _ in 0..active.expire(Instant::now()) {
            out.say("transfer paused");
        }
        active.look_for_room(ctx, Instant::now());
        drop(post(shell.core, replier, &mut active));
        clean_all(shell.core, ctx, &mut stale);
        if lost(shell) || idle(shell.core, &active) && (changed(shell) || newest_prekey_old(ctx)) {
            return rest::serve(source, &mut active, ctx, shell, messages, once).await;
        }
        if active.disk_back(ctx) {
            start(shell, &mut active, ctx);
            drop(ask_half_done(shell, &mut active));
        }
        let wake = Instant::now() + if active.disk_away() { LOOK } else { WAKE };
        let next = active.next_deadline().into_iter().chain(active.next_look());
        let deadline = next.fold(wake, Instant::min);
        let next = next_object(source, ctx, deadline, messages, &mut change, shell);
        let object = match next.await? {
            Next::Nothing => continue,
            Next::Object(object) => object,
            Next::Mail(fetched) => {
                match mail::serve(shell, &mut active, ctx, fetched, messages, once).await {
                    Some(flow) => return Ok(flow),
                    None => continue,
                }
            }
        };
        if let Some(flow) = serve_one(shell, &mut active, ctx, object, messages, once).await? {
            return Ok(flow);
        }
        // While the next object is always here already nothing else waits, and a stop only ends a task
        // that does.
        tokio::task::yield_now().await;
    }
}

/// Notes for `receive_now` whether a transfer is in progress; returns whether none is.
fn idle(core: &Core, active: &Transfers<'_>) -> bool {
    let busy = active.next_deadline().is_some();
    core.inner.receiving.store(busy, Ordering::Relaxed);
    !busy
}

/// Sends what `active` answers, and the guardians' copies of its `ack`s; each `ack` brings its
/// addressee fresh wake tokens.
fn post(core: &Core, replier: &Replier, active: &mut Transfers<'_>) -> Vec<JoinHandle<()>> {
    let (answers, copies) = (active.take_answers(), active.take_copies());
    for answer in answers.iter().chain(&copies) {
        if matches!(answer.reply, control::Reply::Ack { .. }) {
            core.refill(&answer.to, true);
        }
    }
    let mut sending = replier.post(answers);
    sending.extend(replier.post_aside(copies));
    sending
}

/// Whether a pairing or the relay changed since this round was opened.
fn changed(shell: &Shell<'_>) -> bool {
    shell.changed.has_changed().unwrap_or(false)
}

/// Whether the newest prekey is 7 days old (§3.2 rule 1).
fn newest_prekey_old(ctx: &Context<'_>) -> bool {
    ctx.prekeys
        .last()
        .is_some_and(|(created, _)| state::now() >= created.saturating_add(ROTATE))
}

/// Waits until the answers went out, at most [`ACK_OUT`].
async fn wait_sent(sending: Vec<JoinHandle<()>>) {
    let all = async {
        for task in sending {
            let _ = task.await;
        }
    };
    let _ = tokio::time::timeout(ACK_OUT, all).await;
}

/// What [`next_object`] woke for.
enum Next {
    Nothing,
    Object(Incoming),
    Mail(Fetched),
}

/// The next object that is not an answer to a send, waking at `deadline` when the source is quiet
/// (the transfer's progress limit or the hourly prekey check) and when something changed. A chunk
/// that waits on disk for its turn comes first.
async fn next_object(
    source: &mut Source,
    ctx: &Context<'_>,
    deadline: Instant,
    messages: &mut tokio::sync::mpsc::UnboundedReceiver<String>,
    change: &mut watch::Receiver<()>,
    shell: &Shell<'_>,
) -> Result<Next, Error> {
    let deadline = tokio::time::Instant::from_std(deadline);
    if let Some(object) = os_transfer::next_staged(ctx) {
        return Ok(Next::Object(object));
    }
    let mut mail = shell.mail.lock().await;
    loop {
        tokio::select! {
            () = tokio::time::sleep_until(deadline) => return Ok(Next::Nothing),
            Ok(()) = change.changed() => return Ok(Next::Nothing),
            () = shell.core.inner.os.staged.notified() => return Ok(Next::Nothing),
            Some(fetched) = mail.fetched.recv() => return Ok(Next::Mail(fetched)),
            line = messages.recv() => {
                if let Some(line) = line {
                    shell.report.say(&line);
                }
            }
            object = source.next() => {
                let object = object?;
                if !heard(shell, &object) {
                    return Ok(Next::Object(object));
                }
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
