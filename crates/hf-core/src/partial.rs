//! Where a chunk's bytes go while the opener checks it: one `<transfer id>-<index>.partial` file per
//! manifest entry inside a private `.homeflight-partial/` folder of the receive directory, linked to its
//! final name only once the whole transfer verified (§4.6 steps 9 and 10). An existing file is never
//! replaced.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use hf_proto::common::Id16;

use hf_crypto::envelope::ChunkSink;
use hf_proto::Error as ProtoError;

use crate::error::Error;
use crate::fsx::{self, create_private_dir_all, hidden_options, sync_dir};
use crate::origin_mark;
use name::names_for;

mod name;

pub use name::sanitise;
pub(crate) use name::{split, unique_name, visible};

/// The hidden folder of `--dir` where partial files live, mode 0700.
pub const PARTIAL_DIR: &str = ".homeflight-partial";

/// One open partial file.
struct Open {
    partial: PathBuf,
    file: File,
}

/// The partial files of one transfer, one per file of the manifest.
pub struct Partial {
    dir: PathBuf,
    names: Vec<String>,
    files: Vec<Open>,
    pos: Vec<u64>,
    committed: Vec<u64>,
    recovery: Option<Vec<PathBuf>>,
    /// The last error of the disk.
    fault: Option<std::io::Error>,
}

impl Partial {
    /// The partial files of a kind-1 manifest, all created at once; the staging folder is made if it is not
    /// there.
    ///
    /// # Errors
    /// `Usage` for a name [`sanitise`] refuses; `Io` for the folder or a partial file.
    pub fn new(dir: &Path, transfer_id: Id16, names: Vec<String>) -> Result<Self, Error> {
        let names = names_for(names)?;
        let staging = dir.join(PARTIAL_DIR);
        create_private_dir_all(&staging)?;
        let hex = hex::encode(transfer_id);
        let mut files = Vec::with_capacity(names.len());
        for index in 0..names.len() {
            let partial = staging.join(format!("{hex}-{index}.partial"));
            match hidden_options().write(true).create_new(true).open(&partial) {
                Ok(file) => files.push(Open { partial, file }),
                Err(e) => {
                    for open in files {
                        let _ = std::fs::remove_file(&open.partial);
                    }
                    let _ = std::fs::remove_dir(&staging);
                    return Err(e.into());
                }
            }
        }
        let count = names.len();
        Ok(Partial {
            dir: dir.to_path_buf(),
            names,
            files,
            pos: vec![0; count],
            committed: vec![0; count],
            recovery: None,
            fault: None,
        })
    }

    /// Opens the partial files of a parked transfer cut to `lengths`, positioned at their end.
    ///
    /// # Errors
    /// `Usage` for a bad name; `Proto(Rejected)` when a file is shorter than its committed length;
    /// `Io` for a missing or unreadable partial file.
    pub fn resume(
        dir: &Path,
        transfer_id: Id16,
        names: Vec<String>,
        lengths: &[u64],
    ) -> Result<Self, Error> {
        let names = names_for(names)?;
        if lengths.len() != names.len() {
            return Err(Error::Proto(ProtoError::Rejected));
        }
        let staging = dir.join(PARTIAL_DIR);
        let hex = hex::encode(transfer_id);
        let mut files = Vec::with_capacity(names.len());
        for (index, &len) in lengths.iter().enumerate() {
            let partial = staging.join(format!("{hex}-{index}.partial"));
            let file = OpenOptions::new().read(true).write(true).open(&partial)?;
            if file.metadata()?.len() < len {
                return Err(Error::Proto(ProtoError::Rejected));
            }
            file.set_len(len)?;
            files.push(Open { partial, file });
        }
        Ok(Partial {
            dir: dir.to_path_buf(),
            names,
            files,
            pos: lengths.to_vec(),
            committed: lengths.to_vec(),
            recovery: None,
            fault: None,
        })
    }

    /// A completely received transfer whose earlier process started linking its partial files, or `None`
    /// when every partial still has one link and can go through the normal restore and finish path.
    ///
    /// # Errors
    /// `Usage` for a bad name; `Io` for partial file metadata.
    pub fn recovery(
        dir: &Path,
        transfer_id: Id16,
        names: &[String],
    ) -> Result<Option<Self>, Error> {
        let names = names_for(names.to_vec())?;
        let staging = dir.join(PARTIAL_DIR);
        let hex = hex::encode(transfer_id);
        let partials: Vec<PathBuf> = (0..names.len())
            .map(|index| staging.join(format!("{hex}-{index}.partial")))
            .collect();
        let mut started = false;
        for partial in &partials {
            match fsx::names(partial) {
                Ok(names) => started |= names >= 2,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => started = true,
                Err(e) => return Err(e.into()),
            }
        }
        if !started {
            return Ok(None);
        }
        Ok(Some(Partial {
            dir: dir.to_path_buf(),
            names,
            files: Vec::new(),
            pos: Vec::new(),
            committed: Vec::new(),
            recovery: Some(partials),
            fault: None,
        }))
    }

    /// Whether this sink is recovering links rather than restoring and checking the files again.
    #[must_use]
    pub fn is_recovery(&self) -> bool {
        self.recovery.is_some()
    }

    /// Reads up to `buf.len()` bytes of `file` at `offset` on disk, for `Opener::restore`.
    ///
    /// # Errors
    /// `Internal` for an unknown file or a read error.
    pub fn read(&mut self, file: usize, offset: u64, buf: &mut [u8]) -> Result<usize, ProtoError> {
        let handle = self.at(file)?;
        handle
            .seek(SeekFrom::Start(offset))
            .map_err(|_| ProtoError::Internal)?;
        handle.read(buf).map_err(|_| ProtoError::Internal)
    }

    /// Keeps the error of the disk for [`Partial::fault`]: the sink's own says nothing.
    fn noting(&mut self, done: std::io::Result<()>) -> Result<(), ProtoError> {
        done.map_err(|e| {
            self.fault = Some(e);
            ProtoError::Internal
        })
    }

    /// What `e`, of a chunk written here, was: the disk's own error, if it was the disk.
    pub(crate) fn fault(&mut self, e: ProtoError) -> Error {
        self.fault.take().map_or(Error::Proto(e), Error::Io)
    }

    /// The open partial file of `file`.
    fn at(&mut self, file: usize) -> Result<&mut File, ProtoError> {
        self.files
            .get_mut(file)
            .map(|open| &mut open.file)
            .ok_or(ProtoError::Internal)
    }

    /// Marks every partial file as coming from outside, before it has a name to be opened by; `false` when one is
    /// gone, having its name already, or cannot be marked.
    pub(crate) fn mark(&self) -> bool {
        let open = self.files.iter().map(|open| &open.partial);
        let all = open.chain(self.recovery.iter().flatten());
        // One that is gone must not be made again. The rest are marked all the same.
        let unmarked = all.filter(|p| !p.exists() || origin_mark::mark(p).is_err());
        unmarked.count() == 0
    }

    /// Flushes and links every partial file to a fresh name in the receive directory.
    ///
    /// # Errors
    /// `Io` when one cannot be flushed or linked.
    pub fn finish(self) -> Result<Vec<PathBuf>, Error> {
        if let Some(partials) = &self.recovery {
            let mut done = Vec::with_capacity(self.names.len());
            for (partial, name) in partials.iter().zip(&self.names) {
                match fsx::names(partial) {
                    Ok(1) => {
                        done.push(link_fresh(partial, &self.dir, name)?);
                    }
                    Ok(_) => {
                        // Its name may have been taken when it was linked.
                        let linked = linked_as(partial, &self.dir, name);
                        std::fs::remove_file(partial)?;
                        done.push(linked);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        done.push(last_of(&self.dir, name));
                    }
                    Err(e) => return Err(e.into()),
                }
            }
            sync_dir(&self.dir)?;
            return Ok(done);
        }
        for open in &self.files {
            fsx::sync_file(&open.file)?;
        }
        let mut done = Vec::with_capacity(self.names.len());
        for (open, name) in self.files.iter().zip(&self.names) {
            done.push(link_fresh(&open.partial, &self.dir, name)?);
        }
        sync_dir(&self.dir)?;
        Ok(done)
    }
}

#[cfg(all(test, unix))]
mod linked_tests;

#[cfg(test)]
thread_local! {
    /// Test switch: the size at which a file fills the disk.
    pub(crate) static FULL_AT: std::cell::Cell<u64> = const { std::cell::Cell::new(u64::MAX) };
}

/// How many copies of a name are looked at for the one that is `partial`.
const COPIES: usize = 1000;

/// The names [`link_fresh`] tries for `name`, in order.
fn copies(name: &str) -> impl Iterator<Item = String> {
    let (stem, ext) = split(name);
    let copies = (2u64..).map_while(move |n| name::copy_name(stem, ext, n));
    std::iter::once(name.to_owned()).chain(copies.take(COPIES))
}

/// The name in `dir` that [`link_fresh`] gave a partial that is gone: the last one taken.
fn last_of(dir: &Path, name: &str) -> PathBuf {
    let taken = copies(name).take_while(|name| dir.join(name).exists());
    dir.join(taken.last().as_deref().unwrap_or(name))
}

/// The name in `dir` that [`link_fresh`] gave `partial`, which still has its own too.
fn linked_as(partial: &Path, dir: &Path, name: &str) -> PathBuf {
    let found = copies(name).find(|name| fsx::same(partial, &dir.join(name)));
    dir.join(found.as_deref().unwrap_or(name))
}

/// Links `partial` to a name in `dir` that does not exist yet: `name`, then `stem (2).ext`…
/// [`fsx::link_no_replace`] fails atomically on an existing target, so there is no check-then-act race.
fn link_fresh(partial: &Path, dir: &Path, name: &str) -> Result<PathBuf, Error> {
    let first = dir.join(name);
    if fsx::link_no_replace(partial, &first)? {
        return Ok(first);
    }
    let (stem, ext) = split(name);
    for n in 2u64.. {
        let Some(candidate) = name::copy_name(stem, ext, n) else {
            break;
        };
        let candidate = dir.join(candidate);
        if fsx::link_no_replace(partial, &candidate)? {
            return Ok(candidate);
        }
    }
    Err(Error::Usage("no free name".into()))
}

impl ChunkSink for Partial {
    fn write(&mut self, file: usize, data: &[u8]) -> Result<(), ProtoError> {
        let pos = self.pos.get(file).copied().ok_or(ProtoError::Internal)?;
        let len = data.len() as u64;
        let handle = self.at(file)?;
        let sought = handle.seek(SeekFrom::Start(pos));
        let written = sought.and_then(|_| handle.write_all(data));
        #[cfg(test)]
        let written = if pos + len > FULL_AT.get() {
            Err(std::io::ErrorKind::StorageFull.into())
        } else {
            written
        };
        self.noting(written)?;
        *self.pos.get_mut(file).ok_or(ProtoError::Internal)? = pos + len;
        Ok(())
    }

    fn commit(&mut self) -> Result<(), ProtoError> {
        for index in 0..self.pos.len() {
            if self.pos[index] != self.committed[index] {
                let synced = fsx::sync_file(self.at(index)?);
                self.noting(synced)?;
            }
        }
        self.committed.clone_from(&self.pos);
        Ok(())
    }

    fn abort(&mut self) {
        for index in 0..self.files.len() {
            let (pos, done) = (self.pos[index], self.committed[index]);
            if pos <= done {
                continue;
            }
            if let Some(open) = self.files.get_mut(index) {
                let _ = open.file.set_len(done);
                let _ = open.file.seek(SeekFrom::Start(done));
            }
            self.pos[index] = done;
        }
    }
}

#[cfg(test)]
#[path = "partial/tests.rs"]
pub(crate) mod fixture;

#[cfg(test)]
mod disk_tests;

#[cfg(test)]
#[path = "partial/name_tests.rs"]
mod name_tests;

#[cfg(all(test, windows))]
#[allow(clippy::unwrap_used)]
#[path = "partial/hidden_tests.rs"]
mod hidden_tests;
