//! The engine's public interface: one [`Core`] per home, the object the shells use.

mod destinations;
mod device;
mod diagnostics;
pub(crate) mod ending;
mod first;
mod folders;
mod forecast;
mod lan;
mod notes;
mod pairing;
mod phone;
mod send;
#[cfg(debug_assertions)]
mod testing;
mod transfers;

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};
use std::time::Instant;

use hf_delivery::Action;
use tokio::sync::{Notify, Semaphore, broadcast, watch};
use tokio::task::{JoinHandle, JoinSet};

pub use crate::history::Settings;
pub use crate::os_transfer::HttpRequest;
pub use destinations::{Destination, DestinationKind};
pub use device::{DeviceInfo, RelayConfig};
pub use diagnostics::Diagnostics;
pub use folders::Folder;
pub use forecast::Forecast;
pub use lan::LanAnnouncement;
pub use notes::NoteInput;
pub use pairing::{Invitation, InviteBy, PairFailure, PairStart, PairingStep};
pub use phone::{PushService, PushShown, SmallResult, push_shown, receive_small};
pub(crate) use send::device_of;
pub use send::{ByteSource, FileSource};
pub use transfers::{Direction, NoteView, Phrase, Transfer};

use crate::arrival::Automatic;
use crate::card;
use crate::error::Error;
use crate::fsx::set_private_dir;
use crate::history::History;
use crate::lock::Lock;
use crate::push;
use crate::service::Lease;
use crate::service::links::{self, Links};
use crate::service::moved::Moved;
use crate::service::queue::Queue;
use crate::state::{self, FileStore, Store};
use crate::vault::KeyVault;

/// The platform of a device, as its card names it (wire §3.3 key 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    /// Linux.
    Linux = 1,
    /// Windows.
    Windows = 2,
    /// macOS.
    MacOs = 3,
    /// iOS.
    Ios = 4,
    /// iPadOS.
    IpadOs = 5,
    /// Android.
    Android = 6,
    /// An Android tablet, which its card says as a feature: for all but how it is shown it is [`Platform::Android`].
    AndroidTablet = 7,
}

/// What a [`Core`] is opened with.
pub struct Options {
    /// The state directory; one `Core` per home.
    pub home: PathBuf,
    /// What this device runs.
    pub platform: Platform,
    /// The key that seals the state.
    pub vault: Arc<dyn KeyVault>,
    /// Where changes are told.
    pub events: Arc<dyn EventSink>,
    /// Where received files go.
    pub inbox: PathBuf,
    /// What the shell's screen is like now.
    pub surface: Arc<dyn SurfaceState>,
}

/// How the shell is being used, asked when something arrives.
pub trait SurfaceState: Send + Sync {
    /// Whether the session or the screen is locked.
    fn locked(&self) -> bool;
    /// Whether the app is in front.
    fn focused(&self) -> bool;
    /// Whether this is a phone or a tablet.
    fn phone(&self) -> bool;
}

/// A surface that says nothing is automatic: locked, not in front, not a phone.
pub struct NoSurface;

impl SurfaceState for NoSurface {
    fn locked(&self) -> bool {
        true
    }

    fn focused(&self) -> bool {
        false
    }

    fn phone(&self) -> bool {
        false
    }
}

/// What the shell is told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The name or the relay changed; or, where the app does the local search, what
    /// [`Core::lan_announcement`] says.
    Device,
    /// The destinations changed: ask again.
    Destinations,
    /// Something happened in the pairing [`Core::pair_start`] returned `id` for.
    Pairing {
        /// The pairing.
        id: String,
        /// What happened.
        step: PairingStep,
    },
    /// A send or something received changed.
    Transfer(Transfer),
    /// A person's first send waits for [`Core::accept_first`].
    FirstSend {
        /// The transfer id.
        id: String,
        /// The person's destination id.
        from: String,
        /// How many things.
        count: u32,
        /// The size of all of them.
        bytes: u64,
    },
    /// Follows the [`Event::Transfer`] of something received that the shell may act on. The core does
    /// nothing with it.
    Act {
        /// The transfer id.
        id: String,
        /// Done without asking, or offered with a button.
        action: Action,
    },
    /// [`Core::clear_history`] took transfers off the list: ask again.
    History,
}

/// The shell's end of the events.
pub trait EventSink: Send + Sync {
    /// Called after a change is saved.
    fn on_event(&self, event: Event);
}

/// The engine of one home. Cheap to clone; the home stays locked until the last clone is dropped.
#[derive(Clone)]
pub struct Core {
    pub(crate) inner: Arc<Inner>,
}

pub(crate) struct Inner {
    pub(crate) options: Options,
    /// Where the disk of the inbox is mounted, when it is not the system's.
    pub(crate) mount: Option<PathBuf>,
    pub(crate) store: FileStore,
    /// Serialises state changes.
    pub(crate) changes: tokio::sync::Mutex<()>,
    /// What [`Core::device`] answers, so that it cannot fail.
    device: RwLock<DeviceInfo>,
    /// The pairings whose task has not ended, by id.
    pairings: Mutex<HashMap<String, pairing::Running>>,
    /// The task [`Core::start`] spawned.
    pub(crate) service: tokio::sync::Mutex<Option<JoinHandle<()>>>,
    /// Who the service runs for.
    pub(crate) lease: Mutex<Lease>,
    /// Whether the receive loop has a transfer in progress.
    pub(crate) receiving: AtomicBool,
    /// Whom the endpoint lets in: those of the last round.
    #[cfg(feature = "iroh")]
    pub(crate) round: watch::Sender<Vec<iroh::EndpointId>>,
    /// The relations ended since the home was opened.
    pub(crate) ends: AtomicU64,
    /// The files and notes received since the home was opened.
    pub(crate) arrivals: AtomicU64,
    /// The sends that became delivered since the home was opened.
    pub(crate) delivered: AtomicU64,
    /// Marked when a send starts to wait or ends: the watches may change.
    pub(crate) watching: Notify,
    /// Marked at each connection to the relay: one that restarted has lost the watches.
    pub(crate) relay_back: Notify,
    /// Marked when a notice says the link of an invitation was opened.
    pub(crate) invited: Notify,
    /// Marked at each look at the relay and the network, for [`Core::looks`].
    pub(crate) looked: Arc<Notify>,
    /// When the running service last took another iroh relay from its relay.
    iroh_taken: Mutex<Option<Instant>>,
    /// The connections of the receive loop, while it has them.
    pub(crate) links: watch::Sender<Option<Arc<Links>>>,
    /// The answers the receive loop heard, for the sends.
    pub(crate) control: broadcast::Sender<Vec<u8>>,
    /// The bytes moved since the home was opened.
    pub(crate) moved: Arc<Moved>,
    /// Marked when the connections must be opened again: a pairing, or a new relay.
    pub(crate) changed: watch::Sender<()>,
    /// What was sent to the own PCs about relations with people.
    pub(crate) relations: crate::service::relations::Told,
    /// The cards and folder lists sent, for their `ack`s.
    pub(crate) said: crate::service::relations::Told,
    /// The tries to tell of ends and of new tokens.
    pub(crate) waits: crate::service::waits::Waits,
    /// When each device was last told that this one is back.
    pub(crate) greetings: crate::service::greet::Greetings,
    /// What saves aside of the loops, until a stop.
    pub(crate) aside: crate::service::aside::Aside,
    /// When the guardians of people were last asked about their phones.
    pub(crate) asked: crate::push::ask::Asked,
    /// The relations own devices shared with this one.
    pub(crate) sharing: crate::service::shared::Sharing,
    /// The sends being worked on.
    pub(crate) queue: Queue,
    /// The queue's loop and the sends it and [`Core::send_files`] spawned.
    pub(crate) sends: tokio::sync::Mutex<JoinSet<()>>,
    /// The turns to push: two sends at once.
    pub(crate) slots: Arc<Semaphore>,
    history: Mutex<History>,
    /// The push key list last fetched from the relay.
    pub(crate) push_keys: push::Cache,
    /// The peers whose wake tokens are on their way.
    pub(crate) refills: push::refill::Refills,
    /// When each relation's queries were last answered, over every connection.
    pub(crate) answers: Arc<Mutex<push::answers::Limits>>,
    /// The automatic actions of the last minute.
    pub(crate) automatic: Mutex<Automatic>,
    /// What the system's own uploads and downloads share with the engine.
    pub(crate) os: crate::os_transfer::Turns,
    _lock: Lock,
}

impl Core {
    /// Locks the home, making it and its identity on first use.
    ///
    /// # Errors
    /// `Usage` when another `Core` holds the home or its state cannot be opened; `Io` and `Json`; `Newer`, with
    /// nothing written.
    pub fn open(mut options: Options) -> Result<Core, Error> {
        let tablet = options.platform == Platform::AndroidTablet;
        if tablet {
            options.platform = Platform::Android;
        }
        fs::create_dir_all(&options.home)?;
        set_private_dir(&options.home)?;
        let lock = Lock::take(&options.home)?;
        let store = FileStore::new(options.home.clone(), Arc::clone(&options.vault));
        if !store.exists()? {
            store.save(&device::new_identity()?)?;
        }
        let mut state = store.load()?;
        // Before anything is written: it may be of a newer version.
        let history = Mutex::new(History::of(&options, state.settings)?);
        if card::on_platform(&mut state, options.platform as u64, tablet, state::now())? {
            store.save(&state)?;
        }
        Ok(Core {
            inner: Arc::new(Inner {
                mount: crate::fsx::mount_of(&options.inbox),
                device: RwLock::new(device::info(&state, options.platform)?),
                options,
                store,
                changes: tokio::sync::Mutex::new(()),
                pairings: Mutex::default(),
                service: tokio::sync::Mutex::default(),
                lease: Mutex::default(),
                receiving: AtomicBool::new(false),
                #[cfg(feature = "iroh")]
                round: watch::Sender::default(),
                ends: AtomicU64::new(0),
                arrivals: AtomicU64::new(0),
                delivered: AtomicU64::new(0),
                watching: Notify::new(),
                relay_back: Notify::new(),
                invited: Notify::new(),
                looked: Arc::default(),
                iroh_taken: Mutex::default(),
                links: watch::Sender::default(),
                control: links::channel(),
                moved: Arc::default(),
                changed: watch::Sender::default(),
                queue: Queue::default(),
                relations: crate::service::relations::Told::default(),
                said: crate::service::relations::Told::default(),
                waits: crate::service::waits::Waits::default(),
                greetings: crate::service::greet::Greetings::default(),
                aside: crate::service::aside::Aside::default(),
                sharing: crate::service::shared::Sharing::default(),
                asked: crate::push::ask::Asked::default(),
                sends: tokio::sync::Mutex::default(),
                slots: Arc::new(Semaphore::new(send::PUSHES)),
                history,
                push_keys: push::Cache::default(),
                refills: push::refill::Refills::default(),
                answers: Arc::default(),
                automatic: Mutex::default(),
                os: crate::os_transfer::Turns::default(),
                _lock: lock,
            }),
        })
    }

    pub(crate) fn history(&self) -> MutexGuard<'_, History> {
        let history = self.inner.history.lock();
        history.unwrap_or_else(PoisonError::into_inner)
    }
}
