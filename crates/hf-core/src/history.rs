//! The list of sends and receives, kept 30 days in `<home>/history.sealed`, sealed like the state.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use hf_delivery::{Act, Action, FailReason, SendState, WaitReason};
use hf_proto::common::Hash32;
use serde::{Deserialize, Serialize};

use crate::api::{Direction, Options};
use crate::error::Error;
use crate::notes::NoteRecord;
use crate::push::registration::mobile;
use crate::replies;
use crate::vault::{self, KeyVault};

pub(crate) mod clear;
mod full;
mod kept;
mod late;
mod rebuilt;

use kept::{Listed, copy_of, opened};

const FILE: &str = "history.sealed";
const KEPT: u64 = 30 * 24 * 3600;
/// How long a note that arrived stays when finished transfers are not kept.
const NOTE_KEPT: u64 = 24 * 3600;
/// How often progress alone is written.
const WRITE_EVERY: Duration = Duration::from_secs(1);

/// What this device keeps and does by choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[allow(clippy::struct_excessive_bools)] // independent on/off switches
pub struct Settings {
    /// Whether finished transfers stay in the list.
    pub keep_history: bool,
    /// Whether the guardian runs.
    pub guardian: bool,
    /// Whether received links open by themselves.
    pub open_links: bool,
    /// Whether received texts are copied by themselves.
    pub copy_texts: bool,
    /// Whether received files open by themselves.
    pub open_files: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            keep_history: true,
            // A phone does not hold for others unless its user asks.
            guardian: !cfg!(any(target_os = "android", target_os = "ios")),
            open_links: false,
            copy_texts: false,
            open_files: false,
        }
    }
}

/// One send or one receive.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Record {
    pub(crate) id: String,
    pub(crate) direction: Direction,
    /// The other side's identity, hex.
    pub(crate) peer: String,
    pub(crate) peer_name: String,
    pub(crate) names: Vec<String>,
    pub(crate) bytes: u64,
    #[serde(with = "StateDef")]
    pub(crate) state: SendState,
    pub(crate) updated: u64,
    pub(crate) folder: Option<String>,
    /// Received: the directory.
    pub(crate) path: Option<PathBuf>,
    /// Sent: what the queue needs of it.
    #[serde(default)]
    pub(crate) outbox: Option<Outbox>,
    /// Received: the note, for one.
    #[serde(default)]
    pub(crate) note: Option<NoteRecord>,
    /// Received: what the shell may do with it.
    #[serde(default = "show", with = "ActionDef")]
    pub(crate) action: Action,
}

fn show() -> Action {
    Action::Show
}

/// The files of a send as they were when it was sealed, and until when its envelope lasts.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Outbox {
    pub(crate) files: Vec<Source>,
    /// Unix seconds.
    pub(crate) expires: u64,
    /// The identity of the guardian that holds it too, hex.
    #[serde(default)]
    pub(crate) held_by: Option<String>,
    /// Two taps brought nothing: both have to open the app.
    #[serde(default)]
    pub(crate) both_open: bool,
    /// Until when the server mailbox of the receiver is taken to hold it; 0 when never put there.
    #[serde(default)]
    pub(crate) mailed_until: u64,
    /// Of a send that ended: the hash of the last manifest sent, which a late receipt names.
    #[serde(default)]
    pub(crate) manifest_hash: Option<Hash32>,
}

/// One file of a send.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Source {
    pub(crate) path: PathBuf,
    size: u64,
    modified: Option<SystemTime>,
}

impl Source {
    /// The file at `path` now, by its absolute path.
    pub(crate) fn of(path: &Path) -> std::io::Result<Self> {
        let path = std::path::absolute(path)?;
        let info = fs::metadata(&path)?;
        Ok(Source {
            size: info.len(),
            modified: info.modified().ok(),
            path,
        })
    }

    /// Whether the file is still there, with the same size and time.
    pub(crate) fn unchanged(&self) -> bool {
        Source::of(&self.path).is_ok_and(|now| now == *self)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "SendState")]
enum StateDef {
    Preparing,
    Sending(u8),
    HeldBy(String),
    Waiting(#[serde(with = "WaitDef")] WaitReason),
    NeedsYou,
    Retrying,
    Delivered(u64),
    Declined(u64),
    Failed(#[serde(with = "FailDef")] FailReason, u64),
    Expired(u64),
    Cancelled(u64),
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "WaitReason")]
enum WaitDef {
    Tap,
    DeviceOn,
    Accept,
    OpensApp,
    QuotaToday(u64),
    Confirmation,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "FailReason")]
enum FailDef {
    Damaged,
    NoSpace,
    Other,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Action")]
enum ActionDef {
    Auto(#[serde(with = "ActDef")] Act),
    Button(#[serde(with = "ActDef")] Act),
    Show,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Act")]
enum ActDef {
    OpenLink,
    Copy,
    CopyCode,
    OpenFile,
}

/// Whether nothing else will happen to a transfer in this state.
pub(crate) fn finished(state: &SendState) -> bool {
    matches!(
        state,
        SendState::Delivered(_)
            | SendState::Declined(_)
            | SendState::Failed(..)
            | SendState::Expired(_)
            | SendState::Cancelled(_)
    )
}

/// The records of one home, in memory and on disk.
pub(crate) struct History {
    path: PathBuf,
    vault: Arc<dyn KeyVault>,
    records: Vec<Record>,
    /// What is kept of the sends the user cleared, which no list shows.
    cleared: Vec<Record>,
    pub(crate) settings: Settings,
    /// Its shell takes what arrives out of the inbox.
    phone: bool,
    written: Instant,
}

impl History {
    /// # Errors
    /// As [`History::open`].
    pub(crate) fn of(options: &Options, settings: Settings) -> Result<Self, Error> {
        let phone = mobile(options.platform as u64);
        Self::open(&options.home, Arc::clone(&options.vault), settings, phone)
    }

    /// # Errors
    /// `Usage` when the key is not that of the home; `Io` and what the vault says. A file that is damaged
    /// is put aside instead.
    pub(crate) fn open(
        home: &Path,
        vault: Arc<dyn KeyVault>,
        settings: Settings,
        phone: bool,
    ) -> Result<Self, Error> {
        let path = home.join(FILE);
        let Listed { records, cleared } = opened(home, &path, vault.as_ref())?;
        let written = Instant::now();
        let mut history = History {
            path,
            vault,
            records,
            cleared,
            settings,
            phone,
            written,
        };
        history.prune(crate::state::now());
        Ok(history)
    }

    /// Adds `record`, in place of one of the same transfer and direction.
    pub(crate) fn put(&mut self, record: Record) {
        self.records
            .retain(|r| r.id != record.id || r.direction != record.direction);
        self.records.push(record);
        self.save(crate::state::now());
    }

    /// Takes the send `id` off the list.
    pub(crate) fn remove(&mut self, id: &str) {
        self.records
            .retain(|r| r.id != id || r.direction != Direction::Sent);
        self.save(crate::state::now());
    }

    /// Forgets where the received `id` landed and returns it, and whether it is still listed; `None` when it has
    /// no directory or was not.
    pub(crate) fn stored(&mut self, id: &str) -> Option<(Record, bool)> {
        let record = self
            .records
            .iter_mut()
            .find(|r| r.id == id && r.direction == Direction::Received && r.path.is_some())?;
        record.path = None;
        let record = record.clone();
        self.save(crate::state::now());
        let listed = self
            .records
            .iter()
            .any(|r| r.id == id && r.direction == Direction::Received);
        Some((record, listed))
    }

    /// Moves the send `id` to `state` and returns it; `None` when it is not listed or already finished.
    pub(crate) fn update(&mut self, id: &str, state: SendState, now: u64) -> Option<Record> {
        let record = self.records.iter_mut().find(|r| {
            r.id == id && r.direction == Direction::Sent && !finished(&r.state) && r.state != state
        })?;
        let progress = matches!(
            (&record.state, &state),
            (SendState::Sending(_), SendState::Sending(_))
        );
        record.state = state;
        record.updated = now;
        let record = record.clone();
        if !progress {
            self.save(now);
        } else if self.written.elapsed() >= WRITE_EVERY {
            self.save_progress(now);
        }
        Some(record)
    }

    /// Marks the send `id` as needing both apps open; the record, when it was not marked.
    pub(crate) fn ask_both(&mut self, id: &str, now: u64) -> Option<Record> {
        let record = self
            .records
            .iter_mut()
            .find(|r| r.id == id && r.outbox.as_ref().is_some_and(|o| !o.both_open))?;
        record.outbox.as_mut()?.both_open = true;
        record.updated = now;
        let record = record.clone();
        self.save(now);
        Some(record)
    }

    /// The guardian that holds the send `id`.
    pub(crate) fn held_by(&self, id: &str) -> Option<String> {
        self.sent(id)?.outbox?.held_by
    }

    /// Keeps which device, or none, holds the send `id`.
    pub(crate) fn set_held_by(&mut self, id: &str, guardian: Option<&str>) {
        for record in &mut self.records {
            if record.id == id
                && let Some(outbox) = &mut record.outbox
            {
                outbox.held_by = guardian.map(str::to_owned);
            }
        }
        self.save(crate::state::now());
    }

    pub(crate) fn mailed_until(&self, id: &str) -> u64 {
        let outbox = self.sent(id).and_then(|r| r.outbox);
        outbox.map_or(0, |o| o.mailed_until)
    }

    /// Keeps that the server mailbox holds the send `id` until `until`.
    pub(crate) fn set_mailed(&mut self, id: &str, until: u64) {
        for record in &mut self.records {
            if record.id == id
                && let Some(outbox) = &mut record.outbox
            {
                outbox.mailed_until = until;
            }
        }
        self.save(crate::state::now());
    }

    /// Newest first.
    pub(crate) fn list(&mut self, now: u64) -> Vec<Record> {
        self.prune(now);
        let mut list = self.records.clone();
        list.sort_by_key(|r| std::cmp::Reverse(r.updated));
        list
    }

    pub(crate) fn set_settings(&mut self, settings: Settings) {
        self.settings = settings;
        self.save(crate::state::now());
    }

    fn prune(&mut self, now: u64) {
        let keep = self.settings.keep_history;
        let mut records = std::mem::take(&mut self.records);
        records.retain(|r| {
            let age = now.saturating_sub(r.updated);
            // A note is nowhere else: one that arrived stays long enough to be read.
            let unread = r.direction == Direction::Received && r.note.is_some() && age < NOTE_KEPT;
            let listed = keep || unread || !finished(&r.state) || self.goes_on(r);
            self.unsaved(r) || age < KEPT && listed
        });
        self.records = records;
        self.cleared.retain(|r| keep && clear::needed(r, now));
    }

    /// Prunes and writes. A list that cannot be written does not stop a transfer: the next change
    /// writes it again.
    fn save(&mut self, now: u64) {
        self.save_progress(now);
        let _ = self.write(&copy_of(&self.path));
    }

    /// [`History::save`] without the copy, which needs no percentage.
    fn save_progress(&mut self, now: u64) {
        self.prune(now);
        self.written = Instant::now();
        let _ = self.write(&self.path);
    }

    fn write(&self, path: &Path) -> Result<(), Error> {
        let plain = kept::plain(&self.records, &self.cleared)?;
        replies::write(path, &vault::seal(self.vault.as_ref(), &plain)?)
    }
}
