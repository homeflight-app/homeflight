//! What only a phone does.

use std::collections::HashSet;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use hf_delivery::SendState;
use hf_proto::common::Id16;
use tokio::sync::oneshot;

use super::{Core, Direction, NoteView};
use crate::card;
use crate::error::Error;
use crate::push::{PushIdentity, incoming, small};
use crate::replies;
use crate::state::{self, FileStore, State, Store};
use crate::vault::KeyVault;

/// The push service of a phone's platform, numbered as its card and tokens name it (§3.3 key 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushService {
    /// Apple's.
    Apns = 1,
    /// Google's.
    Fcm = 2,
}

/// How long a push may take to be read: the system gives a notification little time.
const PUSH_WAIT: Duration = Duration::from_secs(2);

/// How long with nothing in progress ends [`Core::receive_now`] while nothing has arrived: a sender
/// first tries the direct path for 10 s (`CONNECT_TIMEOUT` in `links.rs`) before it uses the relay.
const FIRST_QUIET: Duration = Duration::from_secs(15);

/// The same once something has arrived.
const QUIET: Duration = Duration::from_secs(5);

/// How often [`Core::receive_now`] looks at what goes on.
const LOOK: Duration = Duration::from_millis(100);

/// What a push shows (wire §11.4).
#[derive(Clone, PartialEq, Eq)]
pub enum PushShown {
    /// The app's fixed text.
    Fixed,
    /// A transfer is announced.
    Notice {
        /// The sender, by the name this device lists it with; empty when it is not to be named: say only
        /// that something comes.
        from: String,
        /// How many files; 1 too when `from` is empty and how many is not known.
        count: u64,
        /// Their total size.
        bytes: u64,
        /// Fetch it now from the relay.
        fetch: bool,
        /// Two taps are needed.
        tap: bool,
        /// `from` is reachable now and one of this device's own sends to it waits: nothing comes.
        mine: bool,
        /// All the files are images. Not told of an own send.
        photos: bool,
    },
    /// The link of an invitation was opened: only the app, opened, goes on with it.
    Invitation {
        /// What the inviter typed.
        name: String,
    },
}

/// By hand, so that no log gets a name.
impl fmt::Debug for PushShown {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            PushShown::Fixed => "Fixed",
            PushShown::Notice { .. } => "Notice(..)",
            PushShown::Invitation { .. } => "Invitation(..)",
        })
    }
}

/// [`Core::on_push`] for a process that cannot open a [`Core`], such as a notification extension
/// while the app runs. It reads the home at `home`, takes no lock and writes nothing. It returns
/// within 2 s, with [`PushShown::Fixed`] for whatever goes wrong. It needs a tokio runtime with time.
pub async fn push_shown(home: PathBuf, vault: Arc<dyn KeyVault>, payload: Vec<u8>) -> PushShown {
    // The vault may block. A task that runs late is left to end by itself: it holds nothing.
    let read = tokio::task::spawn_blocking(move || {
        let store = FileStore::new(home, Arc::clone(&vault));
        incoming::shown(&store, vault, &payload, state::now())
    });
    match tokio::time::timeout(PUSH_WAIT, read).await {
        Ok(Ok(shown)) => shown,
        _ => PushShown::Fixed,
    }
}

/// What [`receive_small`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmallResult {
    /// What to show.
    pub shown: PushShown,
    /// The files it stored, complete.
    pub stored: Vec<PathBuf>,
    /// The link or the text it took.
    pub note: Option<NoteView>,
    /// The transfer of `stored` or of `note`.
    pub id: Option<String>,
}

/// What the end of an extension's time leaves for the answer and the return.
const MARGIN: u32 = 3;

/// [`push_shown`] for an iPhone's notification extension, which also downloads a small send by the
/// relay pipe into `inbox`, or takes a link or a text, when the app does not hold `home` and the sender may write. It returns
/// within `seconds`, stopping 3 s before to leave what is half done for the app; `memory_limit` is
/// the memory the process may use. It never writes the state or the history: the next
/// [`Core::start`] or [`Core::receive_now`] lists what it stored.
pub async fn receive_small(
    home: PathBuf,
    inbox: PathBuf,
    vault: Arc<dyn KeyVault>,
    payload: Vec<u8>,
    seconds: u32,
    memory_limit: u64,
) -> SmallResult {
    let started = Instant::now();
    let shown = push_shown(home.clone(), Arc::clone(&vault), payload.clone()).await;
    let mut result = SmallResult {
        shown,
        stored: Vec::new(),
        note: None,
        id: None,
    };
    let limit = Duration::from_secs(seconds.saturating_sub(MARGIN).into());
    let limit = limit.saturating_sub(started.elapsed());
    let PushShown::Notice {
        fetch: true,
        count,
        bytes,
        ..
    } = result.shown
    else {
        return result;
    };
    // Neither files nor bytes: only the app is asked to look.
    if limit.is_zero() || (count, bytes) == (0, 0) {
        return result;
    }
    let store = FileStore::new(home.clone(), Arc::clone(&vault));
    let Some(announced) = incoming::announced(&store, Arc::clone(&vault), &payload, state::now())
    else {
        return result;
    };
    let transfer = announced.transfer;
    let wanted = small::Wanted {
        home: &home,
        inbox: &inbox,
        transfer,
        sender: announced.sender,
        bytes,
        note: count == 0,
        vault: vault.as_ref(),
        memory_limit,
    };
    let mut fetched = small::Fetched::default();
    small::fetch(&store, &wanted, limit, &mut fetched).await;
    let came = !fetched.stored.is_empty() || fetched.note.is_some();
    result.id = came.then(|| hex::encode(transfer));
    result.stored = fetched.stored;
    result.note = fetched.note.as_ref().map(NoteView::from);
    // Here now, it can be counted, and named with its count.
    if let (Some(name), PushShown::Notice { from, count, .. }) = (announced.held, &mut result.shown)
        && !result.stored.is_empty()
    {
        *from = name;
        *count = result.stored.len() as u64;
    }
    result
}

impl Core {
    /// What to show for a push, whose `hf` field is `payload` (wire §11.4).
    pub async fn on_push(&self, payload: &[u8]) -> PushShown {
        if payload.len() > incoming::NOTICE_MAX {
            return PushShown::Fixed;
        }
        // It came: there is a network.
        self.look_now();
        let vault = Arc::clone(&self.inner.options.vault);
        let shown = push_shown(self.inner.options.home.clone(), vault, payload.to_vec()).await;
        if matches!(shown, PushShown::Notice { tap: true, .. }) {
            self.ready_to_tap(payload).await;
        }
        if matches!(shown, PushShown::Invitation { .. }) {
            self.meet_again().await;
        }
        shown
    }

    /// Receives for at most `seconds` and returns how many transfers arrived complete meanwhile. It
    /// ends sooner after 15 s with nothing in progress while nothing has arrived, or 5 s once a file
    /// or a note has. A service that was not running is stopped again, unless [`Core::start`] is
    /// called meanwhile.
    pub async fn receive_now(&self, seconds: u32) -> u32 {
        let before = self.received_ids();
        self.borrowed(seconds, QUIET).await;
        let new = self.received_ids().difference(&before).count();
        u32::try_from(new).unwrap_or(u32::MAX)
    }

    /// Tries at once, for at most `seconds`, what waits to be sent, and returns how many sends were
    /// delivered meanwhile. It ends sooner after 15 s with nothing in progress, which covers the try
    /// of the direct path. A service that was not running is stopped again, as in
    /// [`Core::receive_now`].
    pub async fn send_now(&self, seconds: u32) -> u32 {
        let before = self.inner.delivered.load(Ordering::Relaxed);
        self.borrowed(seconds, FIRST_QUIET).await;
        let new = self.inner.delivered.load(Ordering::Relaxed) - before;
        u32::try_from(new).unwrap_or(u32::MAX)
    }

    /// Runs the service until quiet (`after`, once something has arrived) or for `seconds`.
    async fn borrowed(&self, seconds: u32, after: Duration) {
        if seconds == 0 {
            return;
        }
        // Dropped with this future, which tells the session to end.
        let (_keep, dropped) = oneshot::channel();
        let limit = Duration::from_secs(seconds.into());
        // Its own task: a caller that gives up half way leaves no service running.
        let session = self.clone().session(self.stops(), limit, after, dropped);
        let session = tokio::spawn(session);
        // A task that died has nothing to add.
        let _ = session.await;
    }

    /// The service borrowed for one [`Core::borrowed`].
    async fn session(
        self,
        stops: u64,
        limit: Duration,
        after: Duration,
        dropped: oneshot::Receiver<()>,
    ) {
        let started = Instant::now();
        if !self.borrow_service(stops).await {
            return;
        }
        // A service that was already running may rest for long: it looks now.
        self.look_now();
        self.wait_quiet(started, limit, after, stops, dropped).await;
        self.return_service().await;
    }

    /// Waits until the session has nothing left to do.
    async fn wait_quiet(
        &self,
        started: Instant,
        limit: Duration,
        after: Duration,
        stops: u64,
        mut dropped: oneshot::Receiver<()>,
    ) {
        let relay = self.inner.store.load().is_ok_and(|s| s.relay.is_some());
        let moved = || self.inner.moved.direct_bytes() + self.inner.moved.relay_bytes();
        // What this phone sends moves bytes too, but only `arrivals` says that something came.
        let arrivals = || self.inner.arrivals.load(Ordering::Relaxed);
        let none = arrivals();
        let (mut quiet, mut seen) = (Instant::now(), (moved(), none));
        while started.elapsed() < limit && !self.stopped_since(stops) {
            tokio::select! {
                _ = &mut dropped => return,
                () = tokio::time::sleep(LOOK) => {}
            }
            // A relay still connecting is not quiet: something may be waiting there.
            let up =
                self.diagnostics().relay_connected || !relay && self.inner.links.borrow().is_some();
            let now = (moved(), arrivals());
            let wait = if now.1 == none { FIRST_QUIET } else { after };
            if !up || self.busy() || now != seen {
                (quiet, seen) = (Instant::now(), now);
            } else if quiet.elapsed() >= wait {
                return;
            }
        }
    }

    /// Whether something is being received or sent; a send that only waits is not.
    fn busy(&self) -> bool {
        let records = self.history().list(state::now());
        self.inner.receiving.load(Ordering::Relaxed)
            || records.iter().any(|r| {
                r.direction == Direction::Sent
                    && matches!(
                        r.state,
                        SendState::Preparing | SendState::Sending(_) | SendState::Retrying
                    )
            })
    }

    /// The transfers this device finished receiving.
    fn received_ids(&self) -> HashSet<Id16> {
        let done = replies::kept(&self.inner.options.home).unwrap_or_default();
        done.iter().map(|f| f.transfer).collect()
    }

    /// Keeps the token the platform's push service gave this device and replaces its card, which then
    /// says how to wake it. `topic` is the APNs topic or the FCM project.
    ///
    /// # Errors
    /// `Usage` for a token outside 1 to 512 bytes or a topic outside 1 to 255; `Io`, `Json` and `Proto`.
    pub async fn set_push_token(
        &self,
        service: PushService,
        token: &str,
        topic: &str,
        sandbox: bool,
    ) -> Result<(), Error> {
        if !(1..=512).contains(&token.len()) || !(1..=255).contains(&topic.len()) {
            return Err(Error::Usage("invalid push token or topic".into()));
        }
        let _changes = self.inner.changes.lock().await;
        let state = self.inner.store.load()?;
        let held = state.push.as_ref();
        let push = PushIdentity {
            service: service as u64,
            token: token.to_owned(),
            topic: topic.to_owned(),
            sandbox,
            platform: self.inner.options.platform as u64,
            keys_issued: held.map_or(0, |p| p.keys_issued),
        };
        // The apps call this at every start: a new card only when something changed.
        if held == Some(&push) {
            self.refill_all();
            return Ok(());
        }
        self.keep_push(state, Some(push))
    }

    /// Forgets the push token: the user turned the notifications off, or the platform took it back.
    /// The new card says that nothing wakes this device, and a peer stops trying once it has it.
    ///
    /// # Errors
    /// `Io`, `Json` and `Proto`.
    pub async fn clear_push_token(&self) -> Result<(), Error> {
        let _changes = self.inner.changes.lock().await;
        let state = self.inner.store.load()?;
        if state.push.is_none() {
            return Ok(());
        }
        self.keep_push(state, None)
    }

    /// Saves `push` and the card that goes with it.
    fn keep_push(&self, mut state: State, push: Option<PushIdentity>) -> Result<(), Error> {
        state.push = push;
        // What the peers hold wakes the old token: each is due a refill.
        state.devices.iter_mut().for_each(|d| {
            d.wake_sent = 0;
            d.watch_token = None;
            d.registered = 0;
        });
        if state.card.is_some() {
            card::replace_card(&mut state, state::now())?;
        }
        self.commit(&state)?;
        self.refill_all();
        self.inner.watching.notify_one();
        Ok(())
    }
}
