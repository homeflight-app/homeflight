//! The engine the app holds, and how it is opened and started.

use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use hf_core::api::{Core, Event, EventSink, Options, Platform, RelayConfig};
use tauri::{AppHandle, Manager};
use tokio::runtime::{Handle, RuntimeFlavor};

use crate::commands::CommandError;
use crate::disk;
use crate::events::WindowSink;
use crate::firewall::firewall_state;
use crate::inbox::{self, Inbox};
use crate::notices::Notices;
use crate::pairings::Pairings;
use crate::relay::default_relay;
use crate::surface::AppSurface;
use crate::vault::{KeyringVault, keyring_locked};

/// How long a command waits for an engine that is being opened again.
const REOPENING: Duration = Duration::from_secs(5);

/// The engine, or why it could not be opened; `None` while it is opened again.
type Slot = Option<Result<Core, CommandError>>;

pub(crate) fn reopening() -> CommandError {
    CommandError {
        code: "closed",
        message: "the engine is being opened again".to_owned(),
    }
}

/// What every command works on.
pub struct AppState {
    core: Mutex<Slot>,
    opened: Condvar,
    /// What the engine is opened with, but for its inbox.
    pub(crate) options: Box<dyn Fn() -> Options + Send + Sync>,
    inbox: Mutex<Inbox>,
    /// Read by each command that works with the engine for a while, written to change it.
    pub gate: tokio::sync::RwLock<()>,
    /// One change of the engine at a time; the stop of one that has not ended yet.
    pub(crate) changing: tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// The app is quitting: the engine is not opened again.
    pub(crate) closed: AtomicBool,
    /// The system does not let the app save where what arrives goes.
    pub(crate) refused: AtomicBool,
    /// The user chose another folder for what arrives.
    pub(crate) chosen: tokio::sync::Notify,
    pub(crate) pairings: Pairings,
    /// A device or a person is being added: the engine may listen, if it waited for that.
    pub adding: tokio::sync::Notify,
    /// The engine is not to listen yet: another folder opens it again, and does not start it.
    pub(crate) quiet: AtomicBool,
    /// The relay of a device that has none.
    pub relay: RelayConfig,
    pub(crate) registering: tokio::sync::Mutex<()>,
}

/// The engine, which is not changed for another while this lives.
pub struct Held<'a> {
    core: Core,
    _gate: tokio::sync::RwLockReadGuard<'a, ()>,
}

impl Deref for Held<'_> {
    type Target = Core;

    fn deref(&self) -> &Core {
        &self.core
    }
}

impl AppState {
    /// Opens the engine; a failure is kept and answered by every command. The inbox of `options` is
    /// the usual one: the user may have chosen another.
    #[must_use]
    pub fn open(options: Options) -> Self {
        let home = options.home.clone();
        let mut inbox = Inbox::recall(&home, options.inbox.clone());
        let before = inbox.used.clone();
        let (folder, chosen) = (before.clone(), inbox.clone());
        // The usual one alone is not asked: nothing hangs on it, and macOS may be asking the user first.
        let changes = inbox.chosen.is_some() || before != inbox.standard;
        let arriving = changes.then(|| disk::ask(&before, move || disk::arriving(&folder)));
        let arriving = arriving.flatten();
        if let Some(dir) = inbox.chosen.clone() {
            inbox.there = disk::ask(&dir, move || chosen.look()).unwrap_or(false);
        }
        if arriving != Some(true) {
            inbox.used = inbox.wanted();
        }
        let used = inbox.used.clone();
        let pairings = Pairings::default();
        let events = pairings.hearing(options.events);
        let again = move || Options {
            home: options.home.clone(),
            platform: options.platform,
            vault: Arc::clone(&options.vault),
            events: Arc::clone(&events),
            inbox: options.inbox.clone(),
            surface: Arc::clone(&options.surface),
        };
        let first = Options {
            inbox: used,
            ..again()
        };
        let refused = home.join(crate::follow::REFUSED).exists();
        let core = Core::open(first).map_err(CommandError::from);
        // Only once the home is this engine's: nobody else writes there now.
        if let Ok(core) = &core {
            if inbox.used != before && arriving.is_some() {
                let people = inbox::people(core, &before);
                let (old, new) = (before.clone(), inbox.used.clone());
                let _ = disk::ask(&before, move || disk::clear(&old, &new, &people));
            }
            // On failure the next start looks for what is left in the folder before.
            let _ = inbox.keep(&home);
        }
        AppState {
            core: Mutex::new(Some(core)),
            opened: Condvar::new(),
            options: Box::new(again),
            inbox: Mutex::new(inbox),
            gate: tokio::sync::RwLock::default(),
            changing: tokio::sync::Mutex::default(),
            closed: AtomicBool::new(false),
            refused: AtomicBool::new(refused),
            chosen: tokio::sync::Notify::new(),
            pairings,
            adding: tokio::sync::Notify::new(),
            quiet: AtomicBool::new(false),
            relay: default_relay(),
            registering: tokio::sync::Mutex::default(),
        }
    }

    /// The engine, for what is asked at once.
    ///
    /// # Errors
    /// Why it could not be opened.
    pub fn core(&self) -> Result<Core, CommandError> {
        let slot = self.core.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(there) = &*slot {
            return there.clone();
        }
        drop(slot);
        // A wait on a thread of the runtime lets another one take its other tasks.
        match Handle::try_current().map(|runtime| runtime.runtime_flavor()) {
            Ok(RuntimeFlavor::MultiThread) => tokio::task::block_in_place(|| self.reopened()),
            _ => self.reopened(),
        }
    }

    /// Whether there is an engine, also one that is only being opened again.
    #[must_use]
    pub fn runs(&self) -> bool {
        let slot = self.core.lock().unwrap_or_else(PoisonError::into_inner);
        !matches!(&*slot, Some(Err(_)))
    }

    /// The engine that is being opened again, once it is.
    fn reopened(&self) -> Result<Core, CommandError> {
        let slot = self.core.lock().unwrap_or_else(PoisonError::into_inner);
        let waited = self
            .opened
            .wait_timeout_while(slot, REOPENING, |slot| slot.is_none());
        let (slot, _) = waited.unwrap_or_else(PoisonError::into_inner);
        slot.clone().unwrap_or_else(|| Err(reopening()))
    }

    /// The engine, for what takes a while: until it is dropped the engine stays this one.
    ///
    /// # Errors
    /// Why it could not be opened; `closed` when that is still being tried.
    pub async fn held(&self) -> Result<Held<'_>, CommandError> {
        let gate = tokio::time::timeout(REOPENING, self.gate.read()).await;
        let gate = gate.map_err(|_| reopening())?;
        let core = self.core()?;
        Ok(Held { core, _gate: gate })
    }

    /// Lets the engine go and opens it with the inbox of now. Only while `gate` is written and the
    /// engine is stopped.
    pub(crate) async fn reopen(&self) {
        self.put(None);
        for tried in 1_u32.. {
            let options = Options {
                inbox: self.inbox().used,
                ..(self.options)()
            };
            // The vault may ask the user, and waits for them.
            let opened = tokio::task::spawn_blocking(|| Core::open(options)).await;
            match opened {
                Ok(Ok(core)) => return self.put(Some(Ok(core))),
                // The last tasks of the engine before may hold its home for a moment. Any other
                // reason is told, and tried again.
                Ok(Err(error)) if tried > 20 => self.put(Some(Err(error.into()))),
                _ => {}
            }
            if self.closed.load(Ordering::SeqCst) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(if tried > 20 { 2000 } else { 50 })).await;
        }
    }

    pub(crate) fn put(&self, slot: Slot) {
        let before = std::mem::replace(
            &mut *self.core.lock().unwrap_or_else(PoisonError::into_inner),
            slot,
        );
        self.opened.notify_all();
        drop(before);
    }

    /// Stops the engine for good.
    pub async fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        let _one = self.changing.lock().await;
        if let Ok(core) = self.core() {
            core.stop().await;
        }
    }

    /// The folders for what arrives.
    #[must_use]
    pub fn inbox(&self) -> Inbox {
        let inbox = self.inbox.lock();
        inbox.unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Whether the chosen folder `dir` is `there`, unless another was chosen meanwhile.
    pub(crate) fn found(&self, dir: &Path, there: bool) {
        let mut inbox = self.inbox.lock().unwrap_or_else(PoisonError::into_inner);
        if inbox.chosen.as_deref() == Some(dir) {
            inbox.there = there;
        }
    }

    /// Changes them, and keeps the change for the next start.
    pub(crate) fn change_inbox(&self, change: impl FnOnce(&mut Inbox)) -> std::io::Result<()> {
        let mut inbox = self.inbox.lock().unwrap_or_else(PoisonError::into_inner);
        change(&mut inbox);
        inbox.keep(&self.home())
    }

    /// The app's own directory.
    pub(crate) fn home(&self) -> PathBuf {
        (self.options)().home
    }
}

/// The name the engine gives every new device.
const UNNAMED: &str = "Homeflight";

/// What a computer called `host` is named: up to the first dot, at most 64 bytes; `None` when that
/// says nothing.
#[must_use]
pub fn computer_name(host: &str) -> Option<String> {
    let name = host.split('.').next().unwrap_or_default().trim();
    let name = &name[..name.floor_char_boundary(64)];
    let says = !name.is_empty() && !name.eq_ignore_ascii_case("localhost");
    says.then(|| name.trim_end().to_owned())
}

impl AppState {
    /// Gives a device that still has the engine's name that of the computer, `host`, so that two
    /// computers do not look the same. A chosen name stays.
    pub async fn take_computer_name(&self, host: &str) {
        let unnamed = self.core().ok().filter(|c| c.device().name == UNNAMED);
        if let (Some(core), Some(name)) = (unnamed, computer_name(host)) {
            // It keeps the engine's name, to be named on the next start.
            let _ = core.set_name(&name).await;
        }
    }
}

/// The window hears every event, and the notices, which need none; what the engine decided to do
/// alone is also performed.
struct AppSink(AppHandle);

impl EventSink for AppSink {
    fn on_event(&self, event: Event) {
        let act = match &event {
            Event::Act { id, action } => Some((id.clone(), *action)),
            _ => None,
        };
        if let Some(notices) = self.0.try_state::<Notices>() {
            notices.hear(&event, Instant::now(), &self.0);
        }
        WindowSink(self.0.clone()).on_event(event);
        if let Some((id, action)) = act
            && self.0.try_state::<AppState>().is_some()
        {
            let app = self.0.clone();
            // Not in the engine's task: the disk may not answer.
            tauri::async_runtime::spawn_blocking(move || {
                // What did not work stays in the list of what was received, with nothing to log.
                let _ = app.state::<AppState>().perform(&app, &id, action);
            });
        }
    }
}

/// The user's Downloads folder: the one the system knows, else `Downloads` in their `home`. Linux knows
/// none without `user-dirs.dirs`, nor does Windows when it was moved to a drive that is not there. It is made
/// when something arrives.
///
/// # Errors
/// When there is no home either.
pub fn downloads(
    known: tauri::Result<PathBuf>,
    home: tauri::Result<PathBuf>,
) -> tauri::Result<PathBuf> {
    known.or_else(|_| Ok(home?.join("Downloads")))
}

/// Opens the engine of this user and starts it, with the default relay on first start.
///
/// # Errors
/// When Tauri does not know the user's directories.
pub fn start(app: &AppHandle) -> tauri::Result<()> {
    let events: Arc<dyn EventSink> = Arc::new(AppSink(app.clone()));
    let home = app.path().app_data_dir()?;
    let state = AppState::open(Options {
        vault: Arc::new(KeyringVault::patient(home.clone(), keyring_locked)),
        home,
        platform: platform(),
        events,
        inbox: downloads(app.path().download_dir(), app.path().home_dir())?.join("Homeflight"),
        surface: Arc::new(AppSurface(app.clone())),
    });
    // Before the engine starts: the sink reads them.
    app.manage(Notices::default());
    app.manage(state);
    // Before the page can ask who this device is.
    tauri::async_runtime::block_on(begin(app));
    Ok(())
}

/// Starts the engine that was just opened, if it was.
pub(crate) async fn begin(app: &AppHandle) {
    let state = app.state::<AppState>();
    let Ok(core) = state.core() else {
        return;
    };
    let host = gethostname::gethostname();
    state.take_computer_name(&host.to_string_lossy()).await;
    state.retire_open_files().await;
    app.state::<Notices>().remember(&core);
    state.recall_invited();
    // Until the firewall has answered: another folder chosen meanwhile starts nothing.
    state.quiet.store(true, Ordering::SeqCst);
    // Whoever keeps the engine keeps it from being opened with another folder.
    drop(core);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        let later = state.listens_later(firewall_state().await);
        state.run(later, crate::follow::follow(&app)).await;
    });
}

fn platform() -> Platform {
    if cfg!(target_os = "windows") {
        Platform::Windows
    } else if cfg!(target_os = "macos") {
        Platform::MacOs
    } else {
        Platform::Linux
    }
}
