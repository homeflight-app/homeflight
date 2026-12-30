//! The finished transfers this device remembers (`received.json`).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use hf_proto::common::{Hash32, Id16, PublicKey};
use serde::{Deserialize, Serialize};

use super::Answer;
use crate::control::Reply;
use crate::error::Error;
use crate::fsx::{private_options, replace, sync_dir};

/// How long a finished transfer is remembered (§4.6 step 7).
const KEEP: u64 = 30 * 24 * 3600;

/// A transfer whose files have their final names.
#[derive(Clone, Serialize, Deserialize)]
pub struct Finished {
    /// The transfer.
    pub transfer: Id16,
    /// The identity of the device that sent it.
    pub sender: PublicKey,
    /// BLAKE3 of the signed manifest.
    pub manifest_hash: Hash32,
    /// Unix seconds.
    pub at: u64,
    /// Where the files are; only known in the run that finished it.
    #[serde(skip)]
    pub dir: PathBuf,
}

impl Finished {
    /// The `ack` of this transfer, by the way `pipe` says.
    #[must_use]
    pub fn ack(&self, pipe: bool) -> Answer {
        Answer {
            to: self.sender,
            pipe,
            reply: Reply::Ack {
                transfer: self.transfer,
                manifest_hash: self.manifest_hash,
            },
        }
    }
}

/// The transfers finished in the last 30 days.
#[derive(Default)]
pub struct Received {
    /// `None` keeps them in memory only.
    path: Option<PathBuf>,
    done: Vec<Finished>,
    /// Those added since the last [`Received::take_fresh`].
    fresh: Vec<Finished>,
    /// What is on disk is not all of `done`.
    unsaved: bool,
}

impl Received {
    /// The list kept in the home directory.
    ///
    /// # Errors
    /// `Io` and `Json` when it is there and cannot be read.
    pub fn open(home: &Path, now: u64) -> Result<Self, Error> {
        let path = home.join(LIST);
        let mut done = match kept(home) {
            // Both damaged: what a relay still holds comes once more, and is then remembered.
            Err(Error::Json(_)) => {
                let _ = fs::rename(&path, path.with_extension("json.bad"));
                Vec::new()
            }
            done => done?,
        };
        done.retain(|f| now.saturating_sub(f.at) < KEEP);
        Ok(Received {
            path: Some(path),
            done,
            fresh: Vec::new(),
            unsaved: false,
        })
    }

    /// The last record of `transfer`, when this device finished it in the last 30 days, whoever sent it.
    #[must_use]
    pub fn get(&self, transfer: &Id16) -> Option<&Finished> {
        self.done.iter().rev().find(|f| f.transfer == *transfer)
    }

    /// [`Received::get`] of the one `sender` sent: another's with the same id is another transfer.
    pub(crate) fn from(&self, sender: &PublicKey, transfer: &Id16) -> Option<&Finished> {
        let mut done = self.done.iter();
        done.find(|f| f.transfer == *transfer && f.sender == *sender)
    }

    /// The transfers finished since the last call, oldest first.
    pub(crate) fn take_fresh(&mut self) -> Vec<Finished> {
        std::mem::take(&mut self.fresh)
    }

    /// Remembers `finished`, writing the list by renaming a temporary file, 0600.
    ///
    /// # Errors
    /// `Io` and `Json`; it is remembered for this run anyway.
    pub fn add(&mut self, finished: Finished) -> Result<(), Error> {
        self.done
            .retain(|f| finished.at.saturating_sub(f.at) < KEEP);
        self.fresh.push(finished.clone());
        self.done.push(finished);
        self.unsaved = true;
        self.settle()
    }

    /// Writes what a disk that was full, or refused it, did not take before.
    ///
    /// # Errors
    /// As [`Received::add`].
    pub(crate) fn settle(&mut self) -> Result<(), Error> {
        if !self.unsaved {
            return Ok(());
        }
        let Some(path) = &self.path else {
            return Ok(());
        };
        let list = serde_json::to_vec(&self.done)?;
        write(path, &list)?;
        self.unsaved = false;
        // Only read when the list is damaged: without it, all of it would be delivered again.
        let _ = write(&path.with_file_name(COPY), &list);
        Ok(())
    }
}

/// The list in `home`, and the same once more.
const LIST: &str = "received.json";
const COPY: &str = "received.copy.json";

/// The transfers `home` finished; none when there is no list. Changes nothing.
///
/// # Errors
/// `Io`, and `Json` for a damaged list with no good copy.
pub(crate) fn kept(home: &Path) -> Result<Vec<Finished>, Error> {
    let copy = || read(&home.join(COPY)).ok().flatten();
    match read(&home.join(LIST)) {
        Ok(Some(done)) => Ok(done),
        Ok(None) => Ok(copy().unwrap_or_default()),
        Err(e @ Error::Json(_)) => copy().ok_or(e),
        Err(e) => Err(e),
    }
}

fn read(path: &Path) -> Result<Option<Vec<Finished>>, Error> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Writes a list by renaming a temporary file, 0600.
pub(crate) fn write(path: &Path, list: &[u8]) -> Result<(), Error> {
    let tmp = path.with_extension("tmp");
    let mut file = private_options()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&tmp)?;
    file.write_all(list)?;
    file.sync_all()?;
    replace(&tmp, path)?;
    if let Some(dir) = path.parent() {
        sync_dir(dir)?;
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn corrupt_received_json_is_moved_aside() {
        let tmp = tempfile::TempDir::new().unwrap();
        let home = tmp.path();
        std::fs::write(home.join("received.json"), b"{not json").unwrap();
        let received = Received::open(home, 0).unwrap();
        assert!(received.done.is_empty());
        assert!(home.join("received.json.bad").exists());
        assert!(!home.join("received.json").exists());
    }
}
