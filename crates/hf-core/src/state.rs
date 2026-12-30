//! What a home keeps (§9): this device's seeds and card, its relay, the devices it paired with and the
//! invites it already used, in one sealed file behind [`Store`], 0600 in a 0700 directory.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use age::secrecy::ExposeSecret;
use hf_crypto::envelope::PrekeySecret;
use hf_crypto::ids::device_id;
use hf_crypto::keys::{IdentityKey, NodeKey, Signer};
use hf_crypto::prekeys::Prekeys;
use hf_proto::common::Id16;
use hf_proto::limits::CLOCK_SKEW_MANIFEST;
use serde::{Deserialize, Serialize};

use crate::api::Folder;
use crate::error::Error;
use crate::format;
use crate::fsx::set_private_dir;
use crate::push::PushIdentity;
use crate::vault::KeyVault;

mod device;
mod half;
mod place;
mod relay;
mod shared;
mod used;

pub use device::{
    Device, Ending, Grant, OldToken, PairKind, PrekeyEntry, Registration, RemoteFolder,
    StoredWakeToken,
};
use place::default_dir;
pub use relay::{IrohRelay, Relay};
pub use shared::{SharedGrant, SharedRelation, Synced};
pub use used::Used;

pub use crate::invitations::StoredInvitation;

/// A secret string that no `Debug` shows.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("..")
    }
}

impl From<String> for Secret {
    fn from(text: String) -> Self {
        Secret(text)
    }
}

impl std::ops::Deref for Secret {
    type Target = String;

    fn deref(&self) -> &String {
        &self.0
    }
}

/// The whole state file.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct State {
    /// This device's name.
    pub name: String,
    /// What it runs, for its card (§3.3 key 4); 0 in a state from before this was kept.
    #[serde(default)]
    pub platform: u64,
    /// It is an Android tablet.
    #[serde(default)]
    pub tablet: bool,
    /// Identity key seed, hex (§3.1).
    pub identity: String,
    /// Mailbox key seed on the relay, hex (§8.1).
    pub mailbox: String,
    /// iroh node key seed, hex (§8.4).
    pub node: String,
    /// This device's prekeys (§3.2), oldest first.
    pub prekeys: Vec<PrekeyEntry>,
    /// The relay, once `relay set` ran.
    pub relay: Option<Relay>,
    /// This user's own `iroh-relay`, from `relay set --iroh-relay`: the one path across the Internet.
    #[serde(default)]
    pub iroh_relay: Option<IrohRelay>,
    /// How the platform's push service wakes this device; `None` on a desktop.
    #[serde(default)]
    pub push: Option<PushIdentity>,
    /// This device's signed card, hex, made at the first pairing.
    pub card: Option<String>,
    /// The paired devices, people's too: for the user's own, [`State::own_devices`].
    pub devices: Vec<Device>,
    /// The pairs this side said yes to with no answer of the other side, apart from `devices`: one whose other
    /// side uses it was made, and goes there.
    #[serde(default)]
    pub half: Vec<Device>,
    /// The ids of the relations with people that ended: nothing with one is accepted again (§3.5 rule 3).
    #[serde(default)]
    pub ended: Vec<Id16>,
    /// The relations this device ended, the oldest first.
    #[serde(default)]
    pub ending: Vec<Ending>,
    /// The relations with people that this device's other devices shared with it.
    #[serde(default)]
    pub shared: Vec<SharedRelation>,
    /// Where this device's other devices may send files to, besides the inbox.
    #[serde(default)]
    pub folders: Vec<Folder>,
    /// When `folders` last changed; 0 if never.
    #[serde(default)]
    pub folders_issued: u64,
    /// The user's choices.
    #[serde(default)]
    pub settings: crate::history::Settings,
    /// The token of what this device seals to itself (wire §4.2), hex; while empty, nothing from itself is taken.
    #[serde(default)]
    pub self_token: Secret,
    /// The invitations by link that wait for their person.
    #[serde(default)]
    pub invitations: Vec<StoredInvitation>,
    /// The most bytes a phone's notification extension downloads; 0 is the first value.
    #[serde(default)]
    pub nse_budget: u64,
    /// The average speed of those downloads, in bytes per second; 0 until one measured it.
    #[serde(default)]
    pub nse_speed: u64,
}

/// Reads and writes the whole state of one home directory.
pub trait Store {
    /// Whether a state file already exists there.
    ///
    /// # Errors
    /// `Io` when the disk does not say: a new state would be written over one that may be there.
    fn exists(&self) -> Result<bool, Error>;
    /// The state.
    ///
    /// # Errors
    /// `Usage` when there is none, `Io` and `Json` when it cannot be read, `Newer`.
    fn load(&self) -> Result<State, Error>;
    /// Writes the state atomically, 0600.
    ///
    /// # Errors
    /// `Io` and `Json`.
    fn save(&self, state: &State) -> Result<(), Error>;
}

/// The files of a home directory, its state sealed by `vault`.
#[derive(Clone)]
pub struct FileStore {
    pub(crate) dir: PathBuf,
    vault: Arc<dyn KeyVault>,
}

impl FileStore {
    /// The store of `dir`, its state sealed by `vault`.
    #[must_use]
    pub fn new(dir: PathBuf, vault: Arc<dyn KeyVault>) -> Self {
        Self { dir, vault }
    }

    fn state(&self) -> PathBuf {
        self.dir.join("state.sealed")
    }
}

impl Store for FileStore {
    fn exists(&self) -> Result<bool, Error> {
        Ok(self.state().try_exists()? || self.dir.join("state.json").try_exists()?)
    }

    fn load(&self) -> Result<State, Error> {
        if !self.exists()? {
            return Err(Error::Usage(format!(
                "no identity in {}: run `hf-cli init`",
                self.dir.display()
            )));
        }
        let plain = crate::vault::read_state(&self.dir, self.vault.as_ref())?;
        read(&plain)
    }

    fn save(&self, state: &State) -> Result<(), Error> {
        fs::create_dir_all(&self.dir)?;
        set_private_dir(&self.dir)?;
        let plain = serde_json::to_vec_pretty(&format::written(state))?;
        crate::vault::write_state(&self.dir, self.vault.as_ref(), &plain)
    }
}

/// The state in `plain`.
pub(crate) fn read(plain: &[u8]) -> Result<State, Error> {
    format::known(plain)?;
    Ok(serde_json::from_slice(plain)?)
}

/// A home directory and its store.
#[derive(Debug, Clone)]
pub struct Home {
    /// Where everything lives.
    pub dir: PathBuf,
    /// The persistence of the state file.
    pub store: FileStore,
}

impl Home {
    /// The home at `dir`, or the default one.
    #[must_use]
    pub fn open(dir: Option<PathBuf>) -> Home {
        let dir = dir.unwrap_or_else(default_dir);
        let vault = Arc::new(crate::vault::FileVault::new(dir.join("master.key")));
        Home {
            store: FileStore::new(dir.clone(), vault),
            dir,
        }
    }

    /// The state.
    ///
    /// # Errors
    /// As [`Store::load`].
    pub fn load(&self) -> Result<State, Error> {
        self.store.load()
    }

    /// The state, with the card made if this is the first pairing or what it says of the guardian
    /// changed, and the prekeys rotated.
    ///
    /// # Errors
    /// As [`Store::load`], [`crate::card::replace_card`] and [`Store::save`].
    pub fn prepare(&self) -> Result<State, Error> {
        let mut state = self.load()?;
        let now = now();
        let mut changed = false;
        let room = crate::guardian::room(&self.dir);
        if state.relay.is_some() && crate::card::outdated(&state, room)? {
            crate::card::next_card(&mut state, now, Some(room))?;
            changed = true;
        }
        changed |= rotate(&mut state, now)?;
        changed |= state.drop_old_halves(now);
        changed |= crate::permissions::follow_labels(&mut state);
        if changed {
            self.store.save(&state)?;
        }
        Ok(state)
    }

    /// The invites this home used (§9.2 rule 4).
    #[must_use]
    pub fn used(&self) -> Used {
        Used {
            path: self.dir.join("used-invites"),
        }
    }
}

/// The 32-byte seed a hex string holds.
///
/// # Errors
/// `Usage` when it is not 32 bytes of hex.
pub fn seed(text: &str) -> Result<[u8; 32], Error> {
    let bytes = hex::decode(text)?;
    bytes
        .as_slice()
        .try_into()
        .map_err(|_| Error::Usage(format!("invalid key of {} bytes", bytes.len())))
}

/// The 16-byte send token a hex string holds.
///
/// # Errors
/// `Usage` when it is not 16 bytes of hex.
pub fn token(text: &str) -> Result<[u8; 16], Error> {
    let bytes = hex::decode(text)?;
    bytes
        .as_slice()
        .try_into()
        .map_err(|_| Error::Usage(format!("invalid token of {} bytes", bytes.len())))
}

/// This device's identity key.
///
/// # Errors
/// `Usage` when the seed is not 32 bytes of hex.
pub fn identity_key(state: &State) -> Result<IdentityKey, Error> {
    Ok(IdentityKey::from_seed(&seed(&state.identity)?))
}

/// This device's iroh node key.
///
/// # Errors
/// `Usage` when the seed is not 32 bytes of hex.
pub fn node_key(state: &State) -> Result<NodeKey, Error> {
    Ok(NodeKey::from_seed(&seed(&state.node)?))
}

/// This device's prekeys (§3.2) with their `created` times, oldest first.
///
/// # Errors
/// `Proto` when a stored string is not an `age::pq` identity.
pub fn prekey_ring(state: &State) -> Result<Vec<(u64, PrekeySecret)>, Error> {
    state
        .prekeys
        .iter()
        .map(|e| Ok((e.created, PrekeySecret::from_secret(&e.secret)?)))
        .collect()
}

/// Rotates this device's prekey when the newest is 7 days old and drops the secrets that outlived
/// their 14 days plus the manifest clock skew. Returns whether the state changed.
///
/// # Errors
/// As [`crate::card::replace_card`].
pub fn rotate(state: &mut State, now: u64) -> Result<bool, Error> {
    let mut prekeys = Prekeys::from_created(state.prekeys.iter().map(|e| e.created).collect());
    let mut changed = false;
    if let Some(created) = prekeys.rotate(now) {
        let secret = PrekeySecret::generate();
        state.prekeys.push(PrekeyEntry {
            created,
            secret: secret.to_secret().expose_secret().to_owned(),
        });
        if state.relay.is_some() {
            crate::card::replace_card(state, now)?;
        }
        changed = true;
    }
    let gone = prekeys.delete_expired(now.saturating_sub(CLOCK_SKEW_MANIFEST));
    if !gone.is_empty() {
        let newest = state.prekeys.last().map(|e| e.created);
        let before = state.prekeys.len();
        state
            .prekeys
            .retain(|e| !gone.contains(&e.created) || Some(e.created) == newest);
        changed |= state.prekeys.len() != before;
    }
    Ok(changed)
}

/// This device's id (§2.5), as a manifest's recipient names it.
///
/// # Errors
/// `Usage` when the seed is not 32 bytes of hex.
pub fn device_id_of(state: &State) -> Result<Id16, Error> {
    Ok(device_id(&identity_key(state)?.public()))
}

/// Unix seconds, shifted by the signed `HF_CLI_TEST_NOW_OFFSET` in debug builds (ignored in release).
#[must_use]
pub fn now() -> u64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    if !cfg!(debug_assertions) {
        return now;
    }
    let offset = std::env::var("HF_CLI_TEST_NOW_OFFSET")
        .ok()
        .and_then(|text| text.parse::<i64>().ok())
        .unwrap_or(0);
    now.saturating_add_signed(offset)
}
#[cfg(test)]
#[test]
fn rotate_works_without_a_relay() {
    let t = 1_700_000_000;
    let mut state = State::default();
    state.prekeys.push(PrekeyEntry {
        created: t,
        secret: String::new(),
    });
    assert!(rotate(&mut state, t + 7 * 24 * 3600).unwrap_or(false));
    assert_eq!(state.prekeys.len(), 2);
    assert!(state.card.is_none());
}
