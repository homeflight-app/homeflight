//! Starting over in a home whose state cannot be opened: what is there is put aside, never deleted.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::error::Error;
use crate::fsx::{create_private_dir_all, sync_dir};
use crate::lock::Lock;
use crate::state;

/// What belongs to the identity of a home. The state goes last: while it is there nothing has started
/// over, and what was cut short is done again.
const OWN: [&str; 16] = [
    "history.sealed",
    "history.sealed.copy",
    "used-invites",
    "mailbox.json",
    "received.json",
    "received.copy.json",
    "two_taps.json",
    "wakes.json",
    "waiting",
    "outgoing",
    "held",
    "small",
    "small.lock",
    "owed.json",
    "state.json",
    "state.sealed",
];

/// Moves the state of `home`, and all that goes with it, into a new directory of `home`, which it
/// returns. The next [`Core::open`](crate::api::Core::open) makes another identity. What the shell keeps there stays.
///
/// # Errors
/// `Usage` while an engine uses the home; `Io`.
pub fn set_aside(home: &Path) -> Result<PathBuf, Error> {
    let _lock = Lock::take(home)?;
    let mut at = state::now();
    let aside = loop {
        let aside = home.join(format!("before-{at}"));
        if !aside.try_exists()? {
            break aside;
        }
        at += 1;
    };
    create_private_dir_all(&aside)?;
    for name in OWN {
        match fs::rename(home.join(name), aside.join(name)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    sync_dir(&aside)?;
    sync_dir(home)?;
    Ok(aside)
}
