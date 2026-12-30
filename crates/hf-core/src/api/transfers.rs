//! What a shell is told of a send or of something received.

use std::path::PathBuf;

use futures_util::future::join_all;
use hf_delivery::{Action, FailReason, SendState, WaitReason, state_phrase};
use serde::{Deserialize, Serialize};

use super::{Core, Event, FileSource, device_of};
use crate::error::Error;
use crate::history::{Record, Settings, finished};
use crate::notes::NoteRecord;
use crate::service::queue::{TOLD, tid};
use crate::service::set_state;
use crate::state::{self, Device, Store};

/// A key of `i18n/*.json` and its values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Phrase {
    /// The key.
    pub key: String,
    /// Placeholder names and their values.
    pub params: Vec<(String, String)>,
}

impl From<hf_delivery::Phrase> for Phrase {
    fn from(phrase: hf_delivery::Phrase) -> Self {
        let params = phrase.params.into_iter();
        Phrase {
            key: phrase.key.into(),
            params: params.map(|(name, value)| (name.into(), value)).collect(),
        }
    }
}

/// Which way a transfer goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Direction {
    /// From this device.
    Sent,
    /// To this device.
    Received,
}

/// A link or a text that came as a note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteView {
    /// The host of a link.
    pub link_host: Option<String>,
    /// The text.
    pub text: Option<String>,
}

impl From<&NoteRecord> for NoteView {
    fn from(note: &NoteRecord) -> Self {
        NoteView {
            link_host: note.host.clone(),
            text: note.text.clone(),
        }
    }
}

/// A send, or something received.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transfer {
    /// The transfer id, hex.
    pub id: String,
    /// Which way it goes.
    pub direction: Direction,
    /// The other side's destination id.
    pub peer: String,
    /// The other side's name.
    pub peer_name: String,
    /// The file names.
    pub names: Vec<String>,
    /// The size of all of them.
    pub bytes: u64,
    /// Where it is.
    pub state: SendState,
    /// The phrase of the state, ready to show.
    pub phrase: Phrase,
    /// Unix seconds.
    pub updated: u64,
    /// Received: the label of the folder it landed in.
    pub folder: Option<String>,
    /// Received: the directory.
    pub path: Option<PathBuf>,
    /// The note, for one.
    pub note: Option<NoteView>,
    /// Received: what the shell may offer.
    pub action: Option<Action>,
    /// Whether [`Core::retry`] would make it again: not for one sent from a stream.
    pub can_retry: bool,
    /// Whether [`Core::cancel`] takes it: a send that has not ended, or one that found no space and goes on
    /// by itself once there is some.
    pub can_cancel: bool,
}

impl From<&Record> for Transfer {
    fn from(record: &Record) -> Self {
        // A note is one thing and has no name.
        let things = record.note.as_ref().map_or(record.names.len(), |_| 1);
        let phrase = match record.direction {
            Direction::Sent => {
                let count = u32::try_from(things).unwrap_or(u32::MAX);
                let both = record.outbox.as_ref().is_some_and(|o| o.both_open);
                match record.state {
                    SendState::Waiting(WaitReason::OpensApp) if both => Phrase {
                        key: "plan.both_open".into(),
                        params: Vec::new(),
                    },
                    SendState::Waiting(WaitReason::OpensApp)
                        if record.outbox.as_ref().is_some_and(|o| o.mailed_until > 0) =>
                    {
                        Phrase {
                            key: "plan.mailbox_24h".into(),
                            params: vec![("name".into(), record.peer_name.clone())],
                        }
                    }
                    _ => state_phrase(&record.state, &record.peer_name, count).into(),
                }
            }
            Direction::Received => Phrase {
                key: "transfer.received".into(),
                params: vec![
                    ("name".into(), record.peer_name.clone()),
                    ("count".into(), things.to_string()),
                ],
            },
        };
        Transfer {
            id: record.id.clone(),
            direction: record.direction,
            peer: record.peer.clone(),
            peer_name: record.peer_name.clone(),
            names: record.names.clone(),
            bytes: record.bytes,
            state: record.state.clone(),
            phrase,
            updated: record.updated,
            folder: record.folder.clone(),
            path: record.path.clone(),
            note: record.note.as_ref().map(NoteView::from),
            action: (record.direction == Direction::Received).then_some(record.action),
            can_retry: record.direction == Direction::Sent && ended_badly(record) && kept(record),
            can_cancel: record.direction == Direction::Sent && !finished(&record.state),
        }
    }
}

/// `record` under the name its peer has now, while it is one of `devices`; the record keeps its own.
fn named(record: &Record, devices: &[Device]) -> Transfer {
    let peer = device_of(&record.peer);
    let Some(device) = devices.iter().find(|d| d.identity == peer) else {
        return record.into();
    };
    let mut record = record.clone();
    device.shown_name().clone_into(&mut record.peer_name);
    Transfer::from(&record)
}

/// Whether a send ended in a way that is worth another try.
fn ended_badly(record: &Record) -> bool {
    matches!(record.state, SendState::Failed(..) | SendState::Expired(_))
}

/// Whether what it sent is still at hand: the note, or the path of every file.
fn kept(record: &Record) -> bool {
    let paths = record.outbox.as_ref().map_or(0, |o| o.files.len());
    record.note.is_some() || (record.outbox.is_some() && paths == record.names.len())
}

/// Whether no file of a send is another one now. What was sealed stands in for one that is gone.
fn same_files(record: &Record) -> bool {
    let mut files = record.outbox.iter().flat_map(|o| &o.files);
    files.all(|file| file.unchanged() || !file.path.exists())
}

impl Core {
    /// `record` as a shell sees it, among `devices`.
    fn shown(&self, record: &Record, devices: &[Device]) -> Transfer {
        let mut transfer = named(record, devices);
        if self.waits_for_space(record) {
            transfer.can_cancel = true;
            transfer.phrase = Phrase {
                key: "state.waiting_space".into(),
                params: Vec::new(),
            };
        }
        transfer
    }

    /// Sends and receives of the last 30 days, newest first.
    #[must_use]
    pub fn transfers(&self) -> Vec<Transfer> {
        let records = self.history().list(state::now());
        let devices = self.inner.store.load().unwrap_or_default().devices;
        records.iter().map(|r| self.shown(r, &devices)).collect()
    }

    /// `record` as a shell is told of it.
    pub(crate) fn told(&self, record: &Record) -> Transfer {
        self.shown(record, &self.inner.store.load().unwrap_or_default().devices)
    }

    /// The checked URL of a received link note. Only a shell's Rust side calls it.
    #[must_use]
    pub fn note_link(&self, id: &str) -> Option<String> {
        let mut records = self.history().list(state::now()).into_iter();
        let record = records.find(|r| r.direction == Direction::Received && r.id == id)?;
        record.note?.link
    }

    /// Where the files of the send `id` were when it was made; empty for a note, something received or
    /// an unknown id. Only a shell's Rust side calls it.
    #[must_use]
    pub fn sent_paths(&self, id: &str) -> Vec<PathBuf> {
        let files = self.sent(id).ok().and_then(|r| r.outbox).map(|o| o.files);
        files.into_iter().flatten().map(|f| f.path).collect()
    }

    /// The shell moved what arrived as `id` out of the inbox: the transfer has no `path` from now on,
    /// so that it is not moved again after a restart, and without a history it leaves the list. An unknown id
    /// does nothing.
    pub async fn received_stored(&self, id: &str) {
        let changes = self.inner.changes.lock().await;
        let record = self.history().stored(id);
        drop(changes);
        if let Some((record, listed)) = record {
            let event = if listed {
                Event::Transfer(self.told(&record))
            } else {
                Event::History
            };
            self.inner.options.events.on_event(event);
        }
    }

    /// Forgets the transfers that ended, for good, and tells [`Event::History`]. What was received or sent stays on
    /// the disk. What goes on stays in the list: what waits, is on its way or is held, a send that found no space
    /// and goes on once there is some, and on a phone what the shell has not taken out of the inbox yet
    /// ([`Core::received_stored`]).
    ///
    /// # Errors
    /// What the disk says when the list cannot be written; then nothing is forgotten.
    pub async fn clear_history(&self) -> Result<(), Error> {
        let changes = self.inner.changes.lock().await;
        self.history().clear()?;
        drop(changes);
        self.inner.options.events.on_event(Event::History);
        Ok(())
    }

    /// Withdraws a send that has not ended, or that found no space and still waits for it: it stops, and its receiver, when reachable, is told to drop
    /// what it has of it; one that cannot be told now is told later.
    ///
    /// # Errors
    /// `Usage` when there is no such send or it already ended.
    pub async fn cancel(&self, id: &str) -> Result<(), Error> {
        let record = self.sent(id)?;
        if self.waits_for_space(&record) && self.drop_full(&record).is_some() {
            return Ok(());
        }
        // Read again: it may have gone on meanwhile.
        let record = self.sent(id)?;
        if finished(&record.state) {
            return Err(Error::Usage(format!("send {id} already ended")));
        }
        let tid = tid(id)?;
        self.keep_hash_of(tid);
        set_state(self, tid, SendState::Cancelled(state::now()));
        self.halt(id).await;
        self.forget(tid);
        self.withdraw(tid, &record);
        Ok(())
    }

    /// Seals a failed or expired send's files or note again, as a new transfer that takes its place in
    /// the list, and returns its id. One that found no space goes on under its own id with what its receiver
    /// has, while what was sealed is kept and the files are the same.
    ///
    /// # Errors
    /// `Usage` when there is no such send, it did not fail or expire or it is being made again; otherwise as
    /// [`Core::send_files`], so `Io` for a file that is not there any more, or [`Core::send_note`].
    pub async fn retry(&self, id: &str) -> Result<String, Error> {
        let again = || Error::Usage(format!("send {id} is already being made again"));
        // Held to the end: a second call meanwhile would send it twice.
        let claim = self.claim(id).ok_or_else(again)?;
        let record = self.sent(id)?;
        if !ended_badly(&record) {
            return Err(Error::Usage(format!("send {id} did not fail or expire")));
        }
        if !kept(&record) {
            return Err(Error::Usage(format!("send {id} cannot be made again")));
        }
        if matches!(record.state, SendState::Failed(FailReason::NoSpace, _)) {
            if self.inner.service.lock().await.is_none() {
                return Err(Error::Usage("start the service before sending".into()));
            }
            let tid = tid(id)?;
            if same_files(&record) && self.take_up(device_of(&record.peer), tid) {
                self.push(claim).await;
                self.inner.queue.wake();
                return Ok(id.to_owned());
            }
            // Its receiver drops its half first: that is the room the new one needs. The copy goes before, so
            // that nothing takes the old one up.
            self.forget(tid);
            let told = join_all(self.withdraw(tid, &record));
            let _ = tokio::time::timeout(TOLD, told).await;
        }
        let new = if let Some(note) = &record.note {
            self.send_note(&record.peer, note.input()).await?
        } else {
            let files = self.sent_paths(id).into_iter().map(FileSource::Path);
            self.send_files(&record.peer, files.collect()).await?
        };
        self.history().remove(id);
        drop(claim);
        Ok(new)
    }

    fn sent(&self, id: &str) -> Result<Record, Error> {
        let records = self.history().list(state::now());
        records
            .into_iter()
            .find(|r| r.direction == Direction::Sent && r.id == id)
            .ok_or_else(|| Error::Usage(format!("no send with id {id}")))
    }

    /// The user's choices.
    #[must_use]
    pub fn settings(&self) -> Settings {
        self.history().settings
    }

    /// Saves the user's choices. Turning `keep_history` off takes every transfer that ended off the list, for
    /// good and at once, with the notes received, and tells [`Event::History`]; what goes on stays, as in
    /// [`Core::clear_history`]. While it is off what ends is not kept, but for that, and a note that arrives stays
    /// for 24 hours, as it is nowhere else.
    ///
    /// # Errors
    /// What the disk says; when the list cannot be written nothing is forgotten and nothing is saved.
    pub async fn set_settings(&self, settings: Settings) -> Result<(), Error> {
        let _changes = self.inner.changes.lock().await;
        let mut state = self.inner.store.load()?;
        let forgets = self.settings().keep_history && !settings.keep_history;
        let before = std::mem::replace(&mut state.settings, settings);
        self.inner.store.save(&state)?;
        if forgets {
            let cleared = self.history().clear();
            if cleared.is_err() {
                state.settings = before;
                self.inner.store.save(&state)?;
            }
            cleared?;
        }
        self.history().set_settings(settings);
        if forgets {
            self.inner.options.events.on_event(Event::History);
        }
        // The next round makes the card say whether this device holds for others.
        self.inner.changed.send_replace(());
        Ok(())
    }
}
