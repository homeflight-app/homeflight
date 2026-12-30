//! The key that seals this home's state, and the sealed form of the state file.
//!
//! `FileVault` keeps the 32-byte master key in a 0600 file beside the state; the desktop app keeps it
//! in the system keyring. The state file is `nonce (24 random bytes) || XChaCha20-Poly1305(master key,
//! nonce, JSON, aad = b"homeflight state v1")`, written atomically as `state.sealed`.

use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use zeroize::Zeroizing;

use crate::error::Error;
use crate::fsx::{link_no_replace, private_options, replace, set_private_dir, sync_dir};
use crate::state::FileStore;

/// Length of the XChaCha20-Poly1305 nonce of a sealed state.
const NONCE: usize = 24;
/// Associated data of a sealed state.
const AAD: &[u8] = b"homeflight state v1";
/// The sealed state file's name.
const SEALED: &str = "state.sealed";
/// How many states this process saved.
static SAVES: AtomicU64 = AtomicU64::new(0);
/// The old plain state file's name.
const PLAIN: &str = "state.json";

/// The text of the error of a sealed file that its key does not open.
pub const STATE_DAMAGED: &str = "the state file cannot be opened: wrong key or damaged";

/// The 32-byte master key of one home.
pub trait KeyVault: Send + Sync {
    /// The master key, made on first use.
    ///
    /// # Errors
    /// `Io` when the key cannot be read or made.
    fn master_key(&self) -> Result<[u8; 32], Error>;
}

/// The key a vault gave, for what must be opened with one and the same.
pub(crate) struct Known(Zeroizing<[u8; 32]>);

impl Known {
    pub(crate) fn of(vault: &dyn KeyVault) -> Result<Self, Error> {
        Ok(Known(Zeroizing::new(vault.master_key()?)))
    }
}

impl KeyVault for Known {
    fn master_key(&self) -> Result<[u8; 32], Error> {
        Ok(*self.0)
    }
}

/// A key vault that keeps the master key in a 0600 file at `path`, usually `<home>/master.key`.
#[derive(Debug, Clone)]
pub struct FileVault {
    path: PathBuf,
}

impl FileVault {
    /// A vault whose key lives at `path`.
    #[must_use]
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    fn read(&self) -> Result<Option<Zeroizing<[u8; 32]>>, Error> {
        match fs::read(&self.path) {
            Ok(bytes) => bytes
                .as_slice()
                .try_into()
                .map(|key| Some(Zeroizing::new(key)))
                .map_err(|_| {
                    Error::Usage(format!("invalid master key in {}", self.path.display()))
                }),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(Error::Io(e)),
        }
    }
}

/// Held while a key is made, so that two at once do not make two.
static MAKING: Mutex<()> = Mutex::new(());

impl FileVault {
    /// Whether the key file is empty and nothing beside it was sealed: a cut at the very first start.
    fn cut_short(&self) -> bool {
        // What the disk does not say may be there.
        let sealed = |name: &str| {
            let there = self.path.with_file_name(name).try_exists();
            there.unwrap_or(true)
        };
        fs::metadata(&self.path).is_ok_and(|file| file.len() == 0)
            && !sealed(SEALED)
            && !sealed("history.sealed")
    }

    /// A new key at `path`, there whole or not at all.
    fn make(&self) -> Result<[u8; 32], Error> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
            set_private_dir(parent)?;
        }
        let key = Zeroizing::new(random::<32>()?);
        // A name of its own: another process may be making one now, and each would link the other's.
        let own = hex::encode(random::<8>()?);
        let tmp = self.path.with_extension(format!("key.{own}.tmp"));
        write_synced(&tmp, &*key)?;
        if self.cut_short() {
            fs::remove_file(&self.path)?;
        }
        let ours = link_no_replace(&tmp, &self.path).inspect_err(|_| {
            let _ = fs::remove_file(&tmp);
        })?;
        if let Some(parent) = self.path.parent() {
            sync_dir(parent)?;
        }
        if ours {
            return Ok(*key);
        }
        // Another process made one meanwhile.
        let _ = fs::remove_file(&tmp);
        self.read()?
            .map(|key| *key)
            .ok_or_else(|| Error::Io(io::Error::other("the master key vanished")))
    }
}

impl KeyVault for FileVault {
    fn master_key(&self) -> Result<[u8; 32], Error> {
        let _one = MAKING.lock().unwrap_or_else(PoisonError::into_inner);
        if !self.cut_short()
            && let Some(key) = self.read()?
        {
            return Ok(*key);
        }
        self.make()
    }
}

/// Writes `bytes` to the private file `path` and waits for the disk.
fn write_synced(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    let mut file = private_options()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

impl fmt::Debug for FileStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileStore")
            .field("dir", &self.dir)
            .finish_non_exhaustive()
    }
}

/// The plain JSON of the state in `dir`: `state.sealed` opened, or an old plain `state.json` read,
/// sealed and deleted.
///
/// # Errors
/// `Usage` when the sealed file cannot be opened; `Io`, `Json` and `Newer` as the files are read.
pub(crate) fn read_state(dir: &Path, vault: &dyn KeyVault) -> Result<Vec<u8>, Error> {
    let sealed = dir.join(SEALED);
    if sealed.try_exists()? {
        return open(vault, &fs::read(&sealed)?);
    }
    let plain_path = dir.join(PLAIN);
    let plain = fs::read(&plain_path)?;
    // A file that does not parse is not deleted: the old copy stays until a good state is written.
    crate::state::read(&plain)?;
    write_sealed(dir, vault, &plain)?;
    fs::remove_file(&plain_path)?;
    Ok(plain)
}

/// Writes `plain` sealed to `dir/state.sealed`, atomically, 0600.
///
/// # Errors
/// `Io` and `Usage` when the seal cannot be made or written.
pub(crate) fn write_state(dir: &Path, vault: &dyn KeyVault, plain: &[u8]) -> Result<(), Error> {
    write_sealed(dir, vault, plain)
}

fn write_sealed(dir: &Path, vault: &dyn KeyVault, plain: &[u8]) -> Result<(), Error> {
    let sealed = seal(vault, plain)?;
    // A name of its own: two saves at once in one file would leave a state that never opens. A crash
    // leaves it, and a later run writes over it.
    let n = SAVES.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!("{SEALED}.{n}.tmp"));
    let saved = write_synced(&tmp, &sealed).and_then(|()| Ok(replace(&tmp, &dir.join(SEALED))?));
    if saved.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    saved?;
    sync_dir(dir)?;
    Ok(())
}

pub(crate) fn seal(vault: &dyn KeyVault, plain: &[u8]) -> Result<Vec<u8>, Error> {
    let key = Zeroizing::new(vault.master_key()?);
    let cipher = XChaCha20Poly1305::new(&Key::from(*key));
    let nonce = random::<NONCE>()?;
    let body = cipher
        .encrypt(
            &XNonce::from(nonce),
            Payload {
                msg: plain,
                aad: AAD,
            },
        )
        .map_err(|_| Error::Usage("the state could not be sealed".into()))?;
    let mut out = nonce.to_vec();
    out.extend_from_slice(&body);
    Ok(out)
}

pub(crate) fn open(vault: &dyn KeyVault, bytes: &[u8]) -> Result<Vec<u8>, Error> {
    let (nonce, body) = bytes.split_at_checked(NONCE).ok_or_else(damaged)?;
    let nonce: [u8; NONCE] = nonce.try_into().map_err(|_| damaged())?;
    let key = Zeroizing::new(vault.master_key()?);
    let cipher = XChaCha20Poly1305::new(&Key::from(*key));
    cipher
        .decrypt(
            &XNonce::from(nonce),
            Payload {
                msg: body,
                aad: AAD,
            },
        )
        .map_err(|_| damaged())
}

fn damaged() -> Error {
    Error::Usage(STATE_DAMAGED.into())
}

fn random<const N: usize>() -> Result<[u8; N], Error> {
    let mut out = [0; N];
    getrandom::fill(&mut out).map_err(|e| Error::Io(io::Error::other(e)))?;
    Ok(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::{FileVault, KeyVault, write_state};
    use crate::fsx::SYNCED;

    /// Two processes at once both find no key; the second to finish must take the first one's.
    #[test]
    fn who_loses_the_race_for_the_key_takes_the_one_that_is_there() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("master.key");
        let vault = FileVault::new(path.clone());
        let first = vault.master_key().unwrap();
        assert_eq!(vault.make().unwrap(), first);
        assert_eq!(std::fs::read(&path).unwrap(), first);
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 1);
    }

    /// Without it a power cut brings back the state before, whose prekeys nobody seals to any more.
    #[test]
    fn a_saved_state_is_on_the_disk_with_its_name() {
        let tmp = tempfile::TempDir::new().unwrap();
        let vault = FileVault::new(tmp.path().join("master.key"));
        write_state(tmp.path(), &vault, b"{}").unwrap();
        SYNCED.with_borrow_mut(Vec::clear);
        write_state(tmp.path(), &vault, b"{}").unwrap();
        SYNCED.with_borrow(|all| assert_eq!(*all, [tmp.path()]));
    }

    /// Another process that starts for the first time at once is writing its own.
    #[test]
    fn a_new_key_leaves_the_one_another_process_is_making() {
        let tmp = tempfile::TempDir::new().unwrap();
        let theirs = tmp.path().join("master.key.tmp");
        std::fs::write(&theirs, [7; 32]).unwrap();
        let vault = FileVault::new(tmp.path().join("master.key"));
        let key = vault.master_key().unwrap();
        assert_eq!(std::fs::read(theirs).unwrap(), [7; 32]);
        assert_eq!(std::fs::read(tmp.path().join("master.key")).unwrap(), key);
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 2);
    }
}
