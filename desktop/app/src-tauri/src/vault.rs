//! The state's master key, kept in the system keyring and nowhere else.

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock, PoisonError};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use hf_core::Error;
use hf_core::vault::KeyVault;
use keyring::Entry;
use zeroize::Zeroizing;

const SERVICE: &str = "app.homeflight.desktop";
const SECRET: &str = "master";
/// Where a key that is damaged goes when another takes its place.
const DAMAGED: &str = "damaged";

/// The text of the error a system without a keyring gives, so that it keeps its own code.
pub const NO_KEYRING: &str = "the system keyring is not available";

/// The text of the error of a keyring that is closed, or that does not let this app read its key.
pub const KEYRING_LOCKED: &str = "the system keyring is locked or refuses its key";

/// The text of the error when a home has a sealed state and the keyring no longer has its key.
pub const KEY_MISSING: &str = "the key of this home is missing from the system keyring";

/// The text of the error of a key that is in the system keyring and is not one.
pub const KEY_DAMAGED: &str = "the key in the system keyring is damaged";

/// The keyring of this computer. It never falls back to a file.
pub struct KeyringVault {
    home: PathBuf,
    key: OnceLock<Zeroizing<[u8; 32]>>,
    /// Says whether the keyring is closed; taken by the first question.
    locked: Mutex<Option<Locked>>,
}

/// Whether the keyring is closed, without a question to the user; `None` when it does not say.
type Locked = fn() -> Option<bool>;

impl KeyringVault {
    /// The vault of the state in `home`.
    #[must_use]
    pub fn new(home: PathBuf) -> Self {
        KeyringVault {
            home,
            key: OnceLock::new(),
            locked: Mutex::default(),
        }
    }

    /// [`KeyringVault::new`], which the first time takes a keyring that is closed, as `locked` says, for
    /// one that refuses: the start of the app does not wait for a password.
    #[must_use]
    pub fn patient(home: PathBuf, locked: Locked) -> Self {
        KeyringVault {
            locked: Mutex::new(Some(locked)),
            ..Self::new(home)
        }
    }
}

impl KeyVault for KeyringVault {
    fn master_key(&self) -> Result<[u8; 32], Error> {
        if let Some(key) = self.key.get() {
            return Ok(**key);
        }
        let locked = self.locked.lock();
        let locked = locked.unwrap_or_else(PoisonError::into_inner).take();
        if locked.is_some_and(|locked| locked() == Some(true)) {
            return Err(Error::Usage(KEYRING_LOCKED.to_owned()));
        }
        // macOS does not say it, but fails instead of asking while this lives.
        #[cfg(target_os = "macos")]
        let _silent = locked.and_then(|_| {
            security_framework::os::macos::keychain::SecKeychain::disable_user_interaction().ok()
        });
        let sealed = self.home.join("state.sealed").try_exists()?;
        let key = read_or_make(sealed)?;
        Ok(**self.key.get_or_init(|| key))
    }
}

/// Whether the keyring where the key is kept is closed; `None` when it does not say, as on macOS and
/// Windows. It asks the user nothing, but is not for a task: it waits for the answer.
#[must_use]
pub fn keyring_locked() -> Option<bool> {
    #[cfg(target_os = "linux")]
    {
        use zbus::blocking::{Proxy, connection::Builder};

        /// How long it has to answer.
        const ANSWER: std::time::Duration = std::time::Duration::from_secs(3);
        let session = Builder::session().ok()?.method_timeout(ANSWER);
        let keyring = Proxy::new(
            &session.build().ok()?,
            "org.freedesktop.secrets",
            "/org/freedesktop/secrets/aliases/default",
            "org.freedesktop.Secret.Collection",
        );
        keyring.ok()?.get_property("Locked").ok()
    }
    #[cfg(not(target_os = "linux"))]
    None
}

/// Why the keyring gave no answer. Only a Linux (`linux`) may have none; macOS and Windows always do,
/// and there what fails is the access to it.
#[must_use]
pub fn unread(error: &keyring::Error, linux: bool) -> Error {
    let locked = match error {
        keyring::Error::PlatformFailure(why) if linux => {
            // The errors of the secret service are not among the types of `keyring`: no session bus,
            // or nobody on it that keeps secrets.
            let why = format!("{why:?}");
            let none = ["Unavailable", "ServiceUnknown", "ServiceNotFound"];
            if none.iter().any(|name| why.contains(name)) {
                return Error::Usage(NO_KEYRING.to_owned());
            }
            false
        }
        keyring::Error::NoStorageAccess(_) | keyring::Error::PlatformFailure(_) => true,
        _ => false,
    };
    Error::Usage(if locked {
        KEYRING_LOCKED.to_owned()
    } else {
        format!("the system keyring failed: {error}")
    })
}

fn failed(error: &keyring::Error) -> Error {
    // Whatever kept it from asking for its password, it is closed.
    if keyring_locked() == Some(true) {
        return Error::Usage(KEYRING_LOCKED.to_owned());
    }
    unread(error, cfg!(target_os = "linux"))
}

fn read_or_make(sealed: bool) -> Result<Zeroizing<[u8; 32]>, Error> {
    let entry = Entry::new(SERVICE, SECRET).map_err(|e| failed(&e))?;
    match entry.get_password() {
        Ok(text) => {
            let text = Zeroizing::new(text);
            match decode(&text) {
                // It opens nothing that is here. It is kept: what was put aside may need it.
                None if !sealed => {
                    let aside = Entry::new(SERVICE, DAMAGED).map_err(|e| failed(&e))?;
                    aside.set_password(&text).map_err(|e| failed(&e))?;
                    make(&entry)
                }
                key => key.ok_or_else(|| Error::Usage(KEY_DAMAGED.to_owned())),
            }
        }
        // A new key could not open a sealed state, and the next save would overwrite it.
        Err(keyring::Error::NoEntry) if sealed => Err(Error::Usage(KEY_MISSING.to_owned())),
        // Only a keyring that answers "there is none" gets a new key.
        Err(keyring::Error::NoEntry) => make(&entry),
        // Closed or refused: there may be a key, so nothing is made nor written.
        Err(e) => Err(failed(&e)),
    }
}

fn make(entry: &Entry) -> Result<Zeroizing<[u8; 32]>, Error> {
    let mut key = Zeroizing::new([0; 32]);
    getrandom::fill(&mut *key).map_err(|e| Error::Io(std::io::Error::other(e)))?;
    let text = Zeroizing::new(STANDARD.encode(*key));
    entry.set_password(&text).map_err(|e| failed(&e))?;
    Ok(key)
}

/// `None` for what is not a key.
fn decode(text: &str) -> Option<Zeroizing<[u8; 32]>> {
    let bytes = Zeroizing::new(STANDARD.decode(text).ok()?);
    Some(Zeroizing::new(bytes.as_slice().try_into().ok()?))
}
