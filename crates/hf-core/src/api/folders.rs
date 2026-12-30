//! The folders of this device that its other devices may send files to.

use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};

use hf_crypto::random;
use serde::{Deserialize, Serialize};

use super::{Core, Event};
use crate::error::Error;
use crate::state::{self, State, Store};

/// As many as the `folders` control holds (§7.5).
const MAX: usize = 64;

/// A destination folder of this device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Folder {
    /// 16 random bytes, hex.
    pub id: String,
    /// What the user calls it, 1 to 64 bytes.
    pub label: String,
    /// The directory.
    pub path: PathBuf,
}

impl Core {
    /// The destination folders.
    #[must_use]
    pub fn folders(&self) -> Vec<Folder> {
        let state = self.inner.store.load();
        state.map(|state| state.folders).unwrap_or_default()
    }

    /// Makes the existing directory `path` a destination folder called `label`.
    ///
    /// # Errors
    /// `Usage` for a label outside 1 to 64 bytes or already used, a path that is not a writable
    /// directory, or a 65th folder; `Io` and `Json`.
    pub async fn add_folder(&self, path: PathBuf, label: &str) -> Result<Folder, Error> {
        if !(1..=64).contains(&label.len()) {
            return Err(Error::Usage("the label must be 1 to 64 bytes".into()));
        }
        let folder = Folder {
            id: hex::encode(random::bytes::<16>()?),
            label: label.to_owned(),
            path: writable_dir(&path)?,
        };
        let _changes = self.inner.changes.lock().await;
        let mut state = self.inner.store.load()?;
        if state.folders.iter().any(|f| f.label == label) {
            return Err(Error::Usage(format!("a folder is already called {label}")));
        }
        if state.folders.len() >= MAX {
            return Err(Error::Usage(format!("at most {MAX} folders")));
        }
        state.folders.push(folder.clone());
        self.save_folders(state)?;
        Ok(folder)
    }

    /// Stops receiving into a folder; the directory and its files stay.
    ///
    /// # Errors
    /// `Usage` when there is no such folder; `Io` and `Json`.
    pub async fn remove_folder(&self, id: &str) -> Result<(), Error> {
        let _changes = self.inner.changes.lock().await;
        let mut state = self.inner.store.load()?;
        let before = state.folders.len();
        state.folders.retain(|f| f.id != id);
        if state.folders.len() == before {
            return Err(Error::Usage(format!("no folder with id {id}")));
        }
        let cancelled = self.cancel_invitations_to(&mut state, id);
        self.save_folders(state)?;
        if cancelled {
            self.inner.options.events.on_event(Event::Destinations);
        }
        Ok(())
    }

    /// Saves a changed list, opens the receive loop's round again with it and tells the own devices.
    fn save_folders(&self, mut state: State) -> Result<(), Error> {
        // Strictly newer, also for two changes in one second.
        state.folders_issued = state::now().max(state.folders_issued + 1);
        self.inner.store.save(&state)?;
        self.inner.changed.send_replace(());
        self.inner.queue.back.notify_one();
        Ok(())
    }
}

/// The absolute path of `path`, when it is a directory a file can be made in.
fn writable_dir(path: &Path) -> Result<PathBuf, Error> {
    let refused = || Error::Usage(format!("{} is not a writable folder", path.display()));
    let path = fs::canonicalize(path).map_err(|_| refused())?;
    let name = format!(".homeflight-probe-{}", hex::encode(random::bytes::<8>()?));
    let probe = path.join(name);
    // Fails for a file too: nothing can be made inside one.
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .map_err(|_| refused())?;
    fs::remove_file(probe)?;
    Ok(path)
}
