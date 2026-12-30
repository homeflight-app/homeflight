//! A person's first sends while they wait for the user's answer: object 0 alone, in the home, so that
//! nothing of them is written where files go. The name of each file says all that answering needs:
//! `<transfer>-<sender>-<expires>.head` while it waits and `.no` once refused.

use std::path::{Path, PathBuf};
use std::time::Instant;

use hf_crypto::envelope::Opener;
use hf_proto::common::{Id16, PublicKey};
use hf_proto::envelope::header::Head;
use hf_proto::envelope::note::Note;

use super::{Context, Outcome, Transfers};
use crate::control::Reply;
use crate::error::Error;
use crate::fsx::{create_private_dir_all, private_options};
use crate::partial::sanitise;
use crate::receive::{Started, open_head};
use crate::replies::Answer;
use crate::source::Incoming;
use crate::state;

/// The most first sends of one person that wait at once.
const MAX: usize = 8;

/// The `decline` reason "by user".
const BY_USER: u64 = 1;

/// One file of the waiting directory.
#[derive(Debug, Clone)]
pub(crate) struct Entry {
    pub(crate) transfer: Id16,
    pub(crate) sender: PublicKey,
    /// When its envelope expires.
    pub(crate) expires: u64,
    pub(crate) refused: bool,
    pub(crate) path: PathBuf,
}

/// A first send that just arrived.
pub(crate) struct FirstSend {
    pub(crate) transfer: Id16,
    pub(crate) sender: PublicKey,
    /// The names that can be shown; none for a note.
    pub(crate) names: Vec<String>,
    pub(crate) count: u32,
    pub(crate) bytes: u64,
}

pub(crate) fn list(dir: &Path) -> Vec<Entry> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries.flatten().filter_map(|e| parse(e.path())).collect()
}

fn parse(path: PathBuf) -> Option<Entry> {
    let refused = match path.extension()?.to_str()? {
        "head" => false,
        "no" => true,
        _ => return None,
    };
    let mut parts = path.file_stem()?.to_str()?.split('-');
    let transfer = hex::decode(parts.next()?).ok()?.try_into().ok()?;
    let sender = hex::decode(parts.next()?).ok()?.try_into().ok()?;
    let expires = parts.next()?.parse().ok()?;
    Some(Entry {
        transfer,
        sender,
        expires,
        refused,
        path,
    })
}

/// Marks the waiting `entry` as refused: its head is not kept.
pub(crate) fn refuse(entry: &Entry) -> Result<(), Error> {
    let marker = entry.path.with_extension("no");
    std::fs::rename(&entry.path, &marker)?;
    private_options().write(true).truncate(true).open(marker)?;
    Ok(())
}

impl<'a> Transfers<'a> {
    /// The first sends that arrived since the last call.
    pub(crate) fn take_first(&mut self) -> Vec<FirstSend> {
        std::mem::take(&mut self.first)
    }

    /// Keeps the head of a first send, once, and notes that the user must be asked.
    pub(super) fn wait(
        &mut self,
        ctx: &Context<'a>,
        opener: &Opener<'_>,
        object: &Incoming,
    ) -> Result<Outcome, Error> {
        let manifest = opener.manifest();
        let (tid, sender) = (manifest.transfer_id, manifest.sender);
        let held = list(ctx.waiting);
        if let Some(entry) = held.iter().find(|e| e.transfer == tid) {
            if entry.refused && entry.sender == sender {
                let reply = Reply::Decline {
                    transfer: tid,
                    reason: BY_USER,
                };
                let (to, pipe) = (sender, object.pipe);
                self.answers.push(Answer { to, pipe, reply });
            }
            return Ok(Outcome::Idle);
        }
        if held.iter().filter(|e| e.sender == sender).count() >= MAX {
            return Ok(Outcome::Refused);
        }
        let files = manifest.files.as_deref().unwrap_or_default();
        let bytes = match manifest.note.as_deref() {
            Some(map) => match Note::decode(map)? {
                Note::Unknown { .. } => return Ok(Outcome::Idle),
                _ => map.len() as u64,
            },
            None => files.iter().map(|f| f.size).sum(),
        };
        create_private_dir_all(ctx.waiting)?;
        let name = format!(
            "{}-{}-{}.head",
            hex::encode(tid),
            hex::encode(sender),
            manifest.expires
        );
        let mut file = private_options()
            .write(true)
            .create_new(true)
            .open(ctx.waiting.join(name))?;
        std::io::Write::write_all(&mut file, &object.bytes)?;
        file.sync_data()?;
        self.first.push(FirstSend {
            transfer: tid,
            sender,
            names: files.iter().filter_map(|f| sanitise(&f.name)).collect(),
            count: u32::try_from(files.len().max(1)).unwrap_or(u32::MAX),
            bytes,
        });
        Ok(Outcome::Idle)
    }

    /// Whether a `cancel` of `tid` by `from` withdrew a waiting first send.
    pub(super) fn withdraw_waiting(&mut self, ctx: &Context<'a>, from: &PublicKey, tid: &Id16) {
        let held = list(ctx.waiting).into_iter();
        for entry in held.filter(|e| e.transfer == *tid && e.sender == *from && !e.refused) {
            if std::fs::remove_file(&entry.path).is_ok() {
                self.withdrawn.push(*tid);
            }
        }
    }

    /// The waiting first sends their sender withdrew since the last call.
    pub(crate) fn take_withdrawn(&mut self) -> Vec<Id16> {
        std::mem::take(&mut self.withdrawn)
    }

    /// Takes up the first sends of people accepted since they arrived, and asks for their chunks.
    pub(super) fn resume_accepted(
        &mut self,
        ctx: &Context<'a>,
        now: Instant,
        started: &mut Started,
    ) {
        for entry in list(ctx.waiting) {
            let accepted = ctx
                .people
                .iter()
                .any(|p| p.identity == entry.sender && p.device.accepted);
            if entry.refused || !accepted || entry.expires <= state::now() {
                continue;
            }
            let Ok(bytes) = std::fs::read(&entry.path) else {
                continue;
            };
            let opens = Head::receive(&bytes).ok().is_some_and(|head| {
                head.header.transfer_id == entry.transfer && open_head(&head, ctx).is_ok()
            });
            if !opens {
                let _ = std::fs::remove_file(&entry.path);
                continue;
            }
            let object = Incoming {
                transfer: entry.transfer,
                n: 0,
                bytes,
                pipe: false,
                pool: None,
                seen: None,
            };
            match self.serve(&object, ctx, now) {
                // No room for it now, or the disk failed: the next start takes it up.
                Ok(Outcome::Refused) | Err(crate::error::Error::Io(_)) => continue,
                Ok(Outcome::Done(names, bytes)) => started.completed.push((names, bytes)),
                Ok(Outcome::Note { finished, note }) => started.notes.push((finished, note)),
                Ok(Outcome::Idle) => {
                    if let Some(t) = self.active.get_mut(&entry.transfer) {
                        self.answers.push(t.ask(now, false));
                    }
                }
                Err(e) => started
                    .dropped
                    .push(crate::receive::drop_note(&entry.transfer, e)),
            }
            let _ = std::fs::remove_file(&entry.path);
        }
    }
}

/// Removes the entries whose envelope expired and returns those that were still waiting.
pub(crate) fn expire(dir: &Path, now: u64) -> Vec<Entry> {
    let mut gone = list(dir);
    gone.retain(|e| e.expires <= now && std::fs::remove_file(&e.path).is_ok());
    gone.retain(|e| !e.refused);
    gone
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
