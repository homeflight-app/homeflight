//! Uploads and downloads that the system runs for the app (iOS `URLSession`): the engine only
//! describes them and takes their results. Nothing here opens a connection. What was described is on disk, so it outlives the app:
//! - a send keeps `<outgoing>/<tid>/system.json` and one body file per object;
//! - a chunk downloaded, or early by the pipe, waits in the staging folder, `<tid>-<n>.os.partial`, until its turn, so that
//!   `parked` deletes it with its transfer.
//!
//! Two ways must not write the same thing at once. While a send is described the engine does not
//! push it, and while the receive loop runs only the loop applies downloaded chunks.

use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use hf_delivery::{SendState, WaitReason};
use hf_proto::common::Id16;
use hf_proto::envelope::header::Head;
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;

use crate::api::{Core, Direction, device_of};
use crate::error::Error;
use crate::fsx::{create_private_dir_all, private_options, replace};
use crate::history::finished;
use crate::outgoing::{OUTGOING_DIR, Spool};
use crate::partial::PARTIAL_DIR;
use crate::push::small;
use crate::replies::Received;
use crate::service::queue::tid;
use crate::service::set_state;
use crate::state::{self, Home, State, Store};
use crate::transfers::{ASK_EVERY, Context, Outcome, Transfers, free};
use crate::{guardian, parked, peer, permissions, pipe, receive};

mod gets;
mod staged;

use staged::{chunk_path, download_path};
pub(crate) use staged::{is_staged, next_staged, stage};

/// How long the engine leaves a described send to the system.
const LEASE: u64 = 10 * 60;

/// The most objects described at a time: each has a copy on disk, and a receiver keeps no more ahead.
const AT_ONCE: usize = 16;

const RECORD: &str = "system.json";

/// One request the system makes for the app. Its headers hold a token or a signature: log none.
#[derive(Clone, PartialEq, Eq)]
pub struct HttpRequest {
    /// The object it moves: 0 is the head, then the chunks.
    pub n: u64,
    /// `PUT` or `GET`.
    pub method: String,
    /// The whole URL.
    pub url: String,
    /// The headers to set.
    pub headers: Vec<(String, String)>,
    /// What a `PUT` sends.
    pub body_file: Option<PathBuf>,
    /// Where a `GET`'s answer goes before [`Core::pipe_done`].
    pub download_to: Option<PathBuf>,
}

/// What [`Core`] keeps in memory for this module.
#[derive(Default)]
pub(crate) struct Turns {
    /// Serialises the changes of the sends' `system.json` and record.
    sends: Mutex<()>,
    /// Held by whoever writes received files: a round of the receive loop, or [`Core::pipe_done`].
    pub(crate) receive: tokio::sync::Mutex<()>,
    /// A downloaded chunk is waiting for the receive loop.
    pub(crate) staged: Notify,
}

/// What `system.json` keeps.
#[derive(Default, Serialize, Deserialize)]
struct Described {
    /// The engine does not push this send before these Unix seconds.
    until: u64,
    /// The objects described and not yet reported.
    open: BTreeSet<u64>,
    /// The objects the system delivered ahead of an earlier one.
    done: BTreeSet<u64>,
}

fn folder(home: &Path, tid: Id16) -> PathBuf {
    home.join(OUTGOING_DIR).join(hex::encode(tid))
}

fn body_path(folder: &Path, pos: u64) -> PathBuf {
    folder.join(format!("object-{pos}"))
}

fn load(folder: &Path) -> Described {
    let text = fs::read(folder.join(RECORD)).unwrap_or_default();
    serde_json::from_slice(&text).unwrap_or_default()
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    let tmp = path.with_extension("tmp");
    let mut file = private_options()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    replace(&tmp, path)?;
    Ok(())
}

/// Whether the send `tid` is with the system now: the engine must not push it.
pub(crate) fn leased(home: &Path, tid: Id16, now: u64) -> bool {
    now < load(&folder(home, tid)).until
}

impl Core {
    /// The requests that move what is left of the transfer `id`: a `PUT` per object of a send not yet
    /// delivered, or a `GET` per chunk missing of a transfer whose head arrived. They are good for 10
    /// minutes (a signed `GET` too, wire §8.3); after that, or a failure, ask again.
    /// At most [`AT_ONCE`] `PUT`s: ask again once these ended. The head's goes first and alone, for the
    /// receiver drops a chunk that comes before it; the chunks may arrive in any order. Every `PUT` goes
    /// to the target itself, never to a guardian. Empty for anything else, and for a send a guardian has
    /// or is being given.
    #[must_use]
    pub fn pipe_requests(&self, id: &str) -> Vec<HttpRequest> {
        let Ok(tid) = tid(id) else { return Vec::new() };
        let Ok(state) = self.inner.store.load() else {
            return Vec::new();
        };
        let requests = match self.sending(id) {
            Some(device) => self.puts(&state, tid, &device),
            None => self.gets(&state, tid),
        };
        requests.unwrap_or_default()
    }

    /// The loop's transfers, with the right to write what is received for one round of it.
    pub(crate) async fn writing_turn<'c, 'a>(
        &'c self,
        home: &Path,
    ) -> Result<(tokio::sync::MutexGuard<'c, ()>, Transfers<'a>), Error> {
        let turn = self.inner.os.receive.lock().await;
        self.take_small().await;
        Ok((turn, Transfers::new(Received::open(home, state::now())?)))
    }

    /// The system has no request of the send `id` left, whatever became of them: the engine takes it back
    /// now, without waiting for [`LEASE`]. For a shell that finds none after a start, or stopped them.
    pub fn pipe_idle(&self, id: &str) {
        let (Ok(tid), Some(device)) = (tid(id), self.sending(id)) else {
            return;
        };
        let folder = folder(&self.inner.options.home, tid);
        let turn = lock(&self.inner.os.sends);
        let mut described = load(&folder);
        if described.until > 0 {
            described.until = 0;
            described.open.clear();
            let saved = serde_json::to_vec(&described).map_err(Error::from);
            // What cannot be written is deleted: the objects that went ahead go twice.
            if saved
                .and_then(|text| write(&folder.join(RECORD), &text))
                .is_err()
            {
                let _ = fs::remove_file(folder.join(RECORD));
            }
        }
        drop(turn);
        self.inner.queue.heard_hex(&device);
    }

    /// Takes the result of the request for object `n` of `id`. `ok` says that the request ran to its
    /// end and, for a `GET`, that its answer is at `download_to`; `status` is the HTTP status.
    #[allow(clippy::unused_async)] // the shells await it.
    pub async fn pipe_done(&self, id: &str, n: u64, ok: bool, status: u16) {
        let Ok(tid) = tid(id) else { return };
        let success = ok && (200..300).contains(&status);
        match self.sending(id) {
            // Nothing to do on a failure to save: the object stays pending and is sent again.
            Some(device) => {
                if matches!(self.uploaded(tid, n, success), Ok(true)) {
                    self.ask_ack(&device);
                } else if !leased(&self.inner.options.home, tid, state::now()) {
                    // The system ended, well or not, with something left: it is the engine's again.
                    self.inner.queue.heard_hex(&device);
                }
            }
            None => self.downloaded(tid, n, success),
        }
    }

    /// Has the queue push the head of a send the system finished, to hear the `ack`. Not at once:
    /// the receiver does not repeat an `ack` within [`ASK_EVERY`] of the last.
    fn ask_ack(&self, device: &str) {
        let (core, device) = (self.clone(), device.to_owned());
        tokio::spawn(async move {
            tokio::time::sleep(ASK_EVERY + ASK_EVERY / 2).await;
            core.inner.queue.heard_hex(&device);
        });
    }

    /// The device of the send `id`, when it is one that has not ended.
    fn sending(&self, id: &str) -> Option<String> {
        let records = self.history().list(state::now());
        let record = records.into_iter().find(|r| r.id == id)?;
        (record.direction == Direction::Sent && !finished(&record.state))
            .then(|| device_of(&record.peer).to_owned())
    }

    fn puts(&self, state: &State, tid: Id16, device: &str) -> Result<Vec<HttpRequest>, Error> {
        // The target is off: a relay takes no `PUT` for it, and the guardian is the engine's to talk to.
        let handing = self.inner.queue.handing().contains(&tid);
        if handing || self.holder(state, tid).is_some() {
            return Ok(Vec::new());
        }
        let now = state::now();
        let peer = peer::find(state, device, now)?;
        let to = pipe::target(state, &peer.prekey.identity, peer.token)?;
        let _turn = lock(&self.inner.os.sends);
        // Fails while the send is still being sealed: that task must not be stopped.
        let mut spool = Spool::open(&home(self), tid)?;
        self.stop_push(&hex::encode(tid));
        let folder = folder(&self.inner.options.home, tid);
        let mut described = load(&folder);
        described.until = now.saturating_add(LEASE);
        described.open.clear();
        let mut requests = Vec::new();
        for pos in spool.delivered()..=spool.len() as u64 {
            if described.done.contains(&pos) {
                continue;
            }
            if requests.len() == AT_ONCE {
                break;
            }
            let (n, bytes) = spool.object_at(pos)?;
            let path = body_path(&folder, pos);
            // Never rewritten: the system may be reading it.
            if fs::metadata(&path).map_or(true, |m| m.len() != bytes.len() as u64) {
                write(&path, &bytes)?;
            }
            let put = hf_transport_relay::described_put(
                &to.origin,
                (to.mailbox, tid, n),
                &to.token,
                bytes.len() as u64,
            );
            described.open.insert(pos);
            requests.push(HttpRequest {
                n,
                method: "PUT".into(),
                url: put.url,
                headers: put.headers,
                body_file: Some(path),
                download_to: None,
            });
        }
        // With nothing to describe the engine keeps the send.
        if !requests.is_empty() {
            write(&folder.join(RECORD), &serde_json::to_vec(&described)?)?;
        }
        Ok(requests)
    }

    /// The bookkeeping of the engine's own push, for objects that may end in any order; true when
    /// this left nothing to deliver.
    fn uploaded(&self, tid: Id16, pos: u64, success: bool) -> Result<bool, Error> {
        let _turn = lock(&self.inner.os.sends);
        let mut spool = Spool::open(&home(self), tid)?;
        if pos > spool.len() as u64 {
            return Ok(false);
        }
        let folder = folder(&self.inner.options.home, tid);
        let mut described = load(&folder);
        described.open.remove(&pos);
        if success && pos >= spool.delivered() {
            described.done.insert(pos);
        }
        let core = self.clone();
        spool.on_state(move |to| set_state(&core, tid, to));
        let mut moved = false;
        while described.done.remove(&spool.delivered()) {
            moved |= spool.note(spool.delivered())?;
        }
        if success {
            let _ = fs::remove_file(body_path(&folder, pos));
        }
        let all = spool.delivered() > spool.len() as u64;
        if all {
            // Only the `ack` is missing, and the queue's next push of the head gets it: not before
            // the receiver would answer it.
            described.open.clear();
            described.until = state::now().saturating_add(ASK_EVERY.as_secs());
            spool.tell(SendState::Waiting(WaitReason::Confirmation));
        } else if moved {
            spool.tell_progress();
        }
        if described.open.is_empty() && !all {
            described.until = 0;
        }
        write(&folder.join(RECORD), &serde_json::to_vec(&described)?)?;
        Ok(all && moved)
    }
}

fn home(core: &Core) -> Home {
    Home {
        dir: core.inner.options.home.clone(),
        store: core.inner.store.clone(),
    }
}

fn lock(mutex: &Mutex<()>) -> std::sync::MutexGuard<'_, ()> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
