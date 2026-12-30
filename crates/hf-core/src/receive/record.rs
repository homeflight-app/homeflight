//! What `receive` tells: its lines, the records of what arrived and the shell's events.

use std::path::Path;
use std::time::{Instant, SystemTime};

use hf_delivery::{Action, SendState};
use hf_proto::common::Id16;
use hf_proto::envelope::note::Note;
use serde_json::json;
use tokio::task::JoinHandle;

use super::{Flow, Shell, post, wait_sent};
use crate::api::{Core, Direction, Event};
use crate::arrival;
use crate::history::Record;
use crate::notes::{self, NoteRecord};
use crate::replies::Finished;
use crate::report::Report;
use crate::service::add_record;
use crate::state::{self, State, Store};
use crate::transfers::{Context, Transfers};

/// Says that receiving in `dir` has started.
pub(super) fn announce(report: &dyn Report, dir: &Path) {
    report.result(
        &json!({"receiving": true, "dir": dir}),
        &format!("receiving in {}", dir.display()),
    );
}

/// Ends a `--once` run: lets the `ack` out and says what is left.
pub(super) async fn end_once(
    sending: Vec<JoinHandle<()>>,
    messages: &mut tokio::sync::mpsc::UnboundedReceiver<String>,
    out: &dyn Report,
) -> Flow {
    wait_sent(sending).await;
    drain(messages, out);
    Flow::Done
}

/// Reports a finished transfer as its JSON answer and its line for people, and tells the shell.
pub(super) fn report(shell: &Shell<'_>, names: Vec<String>, bytes: u64, finished: &Finished) {
    let dir = &finished.dir;
    shell.report.result(
        &json!({"received": names, "bytes": bytes}),
        &format!("{} received in {}", names.join(", "), dir.display()),
    );
    filed(shell.core, shell.state, names, bytes, finished);
}

/// Lists a finished transfer of files and tells the shell.
pub(crate) fn filed(
    core: &Core,
    state: &State,
    names: Vec<String>,
    bytes: u64,
    finished: &Finished,
) {
    let dir = &finished.dir;
    let folder = state.folders.iter().find(|f| &f.path == dir);
    let record = Record {
        folder: folder.map(|f| f.label.clone()),
        path: Some(dir.clone()),
        ..record_of(core, state, finished, names, bytes)
    };
    arrived(core, record);
}

/// Tells of a note that arrived. Neither its URL nor its text goes in the report.
pub(super) fn report_note(shell: &Shell<'_>, finished: &Finished, note: Note) {
    let note = notes::received(note);
    let bytes = note.bytes();
    let answer = json!({"received": [], "bytes": bytes, "note": true});
    shell.report.result(&answer, "note received");
    let record = Record {
        note: Some(note),
        ..record_of(shell.core, shell.state, finished, Vec::new(), bytes)
    };
    arrived(shell.core, record);
}

/// Lists a note that a notice of its own already told of: it gets its button, and nothing acts by itself later.
pub(crate) fn told_before(core: &Core, state: &State, finished: &Finished, note: NoteRecord) {
    let bytes = note.bytes();
    let mut record = Record {
        note: Some(note),
        ..record_of(core, state, finished, Vec::new(), bytes)
    };
    record.action = arrival::offered(&record);
    add_record(core, record);
}

/// Lists what arrived with what the shell may do about it, and tells the shell both.
fn arrived(core: &Core, mut record: Record) {
    // Read again: the round's state may be older than the last pairing or removal.
    let state = core.inner.store.load();
    let action = state.map_or(Action::Show, |state| {
        arrival::decide_for(core, &state, &record)
    });
    record.action = action;
    let id = record.id.clone();
    add_record(core, record);
    if action != Action::Show {
        let events = &core.inner.options.events;
        events.on_event(Event::Act { id, action });
    }
}

/// The record of something received, in no folder.
fn record_of(
    core: &Core,
    state: &State,
    finished: &Finished,
    names: Vec<String>,
    bytes: u64,
) -> Record {
    core.inner.queue.heard(&finished.sender);
    let sender = hex::encode(finished.sender);
    let mut id = hex::encode(finished.transfer);
    let records = core.history().list(finished.at);
    // Someone else's id: it must not take that one's place in the list.
    if records
        .iter()
        .any(|r| r.direction == Direction::Received && r.id == id && r.peer != sender)
    {
        id = format!("{id}-{sender}");
    }
    let name = state.devices.iter().find(|d| d.identity == sender);
    let name = name.map(|d| d.name.clone()).unwrap_or_default();
    Record {
        id,
        direction: Direction::Received,
        peer: sender,
        peer_name: name,
        names,
        bytes,
        state: SendState::Delivered(finished.at),
        updated: finished.at,
        folder: None,
        path: None,
        outbox: None,
        note: None,
        action: Action::Show,
    }
}

/// Says the diagnostics the answer tasks left since the last call.
pub(super) fn drain(messages: &mut tokio::sync::mpsc::UnboundedReceiver<String>, out: &dyn Report) {
    while let Ok(line) = messages.try_recv() {
        out.say(&line);
    }
}

/// Reopens what was parked, and takes up what was accepted since it arrived.
pub(super) fn start<'a>(shell: &Shell<'_>, active: &mut Transfers<'a>, ctx: &Context<'a>) {
    let started = active.start(ctx, Instant::now(), SystemTime::now());
    for reason in started.dropped {
        shell.report.say(&format!("transfer discarded: {reason}"));
    }
    // With no room for an accepted one, it goes on waiting.
    shell.core.hold_waiting(&[]);
    tell_waiting(shell, active);
    let finished = active.received.take_fresh();
    for ((names, bytes), finished) in started.completed.into_iter().zip(finished) {
        report(shell, names, bytes, &finished);
    }
    for (finished, note) in started.notes {
        report_note(shell, &finished, note);
    }
}

/// Asks for what is missing of the transfers left half done.
pub(super) fn ask_half_done(shell: &Shell<'_>, active: &mut Transfers<'_>) -> Vec<JoinHandle<()>> {
    let held = |tid: &Id16| shell.core.inner.moved.is_held(tid);
    active.ask_half_done(Instant::now(), held);
    post(shell.core, shell.replier, active)
}

/// Tells the shell of the first sends that arrived, and of those withdrawn while they waited.
pub(super) fn tell_waiting(shell: &Shell<'_>, active: &mut Transfers<'_>) {
    shell.core.ask_first(shell.state, active.take_first());
    for tid in active.take_withdrawn() {
        let now = state::now();
        shell.core.end_waiting(&tid, SendState::Cancelled(now));
    }
}
