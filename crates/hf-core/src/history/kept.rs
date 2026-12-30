//! The list of transfers on the disk: it is there twice, and a damaged one is put aside.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::Record;
use super::rebuilt::waiting;
use crate::error::Error;
use crate::format;
use crate::fsx::link_no_replace;
use crate::vault::{self, KeyVault, Known};

/// Where the same list is a second time, for when the disk damages the first.
pub(super) fn copy_of(path: &Path) -> PathBuf {
    path.with_extension("sealed.copy")
}

/// The list as it is written, with its number.
#[derive(Serialize)]
struct List<'a> {
    records: &'a [Record],
    cleared: &'a [Record],
}

/// The list, and what is kept of the sends that were cleared from it.
#[derive(Deserialize)]
pub(super) struct Listed {
    pub(super) records: Vec<Record>,
    #[serde(default)]
    pub(super) cleared: Vec<Record>,
}

/// What is sealed of them.
pub(super) fn plain(records: &[Record], cleared: &[Record]) -> Result<Vec<u8>, Error> {
    let list = List { records, cleared };
    Ok(serde_json::to_vec(&format::written(list))?)
}

/// The records in `plain`; one from before there was a number is the bare list.
fn parsed(plain: &[u8]) -> Result<Listed, Error> {
    if plain.first() == Some(&b'[') {
        return Ok(bare(serde_json::from_slice(plain)?));
    }
    format::known(plain)?;
    Ok(serde_json::from_slice(plain)?)
}

fn bare(records: Vec<Record>) -> Listed {
    let cleared = Vec::new();
    Listed { records, cleared }
}

/// The list at `path`; `None` when there is no file.
fn read(path: &Path, key: &Known) -> Result<Option<Listed>, Error> {
    match fs::read(path) {
        Ok(bytes) => parsed(&vault::open(key, &bytes)?).map(Some),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// The list of `home`, or its copy when it is damaged: the sends that wait are only there. The
/// damaged one is put aside, and with no copy the sends that wait are listed from what was sealed of them. One of a
/// newer version stays, and is an error. One that a wrong key does not open stays, and is an error. So is one the disk
/// does not give, when its copy is no better.
pub(super) fn opened(home: &Path, path: &Path, vault: &dyn KeyVault) -> Result<Listed, Error> {
    // Asked for once: the same key opens the list and judges it.
    let key = Known::of(vault)?;
    let copy = copy_of(path);
    let second = read(&copy, &key);
    if let Err(Error::Newer) = second {
        return Err(Error::Newer);
    }
    match read(path, &key) {
        Ok(Some(records)) => return Ok(records),
        Err(Error::Newer) => return Err(Error::Newer),
        // None yet, or it was put aside and nothing was written since.
        Ok(None) => {}
        Err(e @ Error::Io(_)) => return second.ok().flatten().ok_or(e),
        Err(e) => {
            // The state opens with this key, so it is the list that is damaged.
            vault::read_state(home, &key).map_err(|_| e)?;
            put_aside(path)?;
        }
    }
    match second {
        Ok(records) => Ok(records.unwrap_or_else(|| bare(waiting(home)))),
        Err(e @ Error::Io(_)) => Err(e),
        Err(e) => {
            vault::read_state(home, &key).map_err(|_| e)?;
            put_aside(&copy)?;
            Ok(bare(waiting(home)))
        }
    }
}

/// Renames `path` to a name of its own that ends in `.bad`; nothing is ever deleted.
fn put_aside(path: &Path) -> Result<(), Error> {
    let name = path.to_string_lossy();
    for n in 1u32.. {
        let n = if n == 1 { String::new() } else { n.to_string() };
        if link_no_replace(path, Path::new(&format!("{name}.bad{n}")))? {
            break;
        }
    }
    Ok(())
}
