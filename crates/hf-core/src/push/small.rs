//! A small send lands while an iPhone sleeps: its notification extension, another
//! process, downloads it by the relay pipe. It never writes the state or the history: what it learns
//! goes to `<home>/small/`, which the app takes up.

use std::fs::{self, File};
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use hf_proto::common::{Hash32, Id16, PublicKey, Verified};
use hf_proto::envelope::manifest::{KIND_FILES, KIND_NOTE};
use hf_proto::identity::card::SignedCard;
use serde::{Deserialize, Serialize};

use crate::api::Core;
use crate::error::Error;
use crate::fsx::{create_private_dir_all, private_options, replace, sync_dir, try_lock};
use crate::lock::Lock;
use crate::notes::NoteRecord;
use crate::permissions::{self, Places, Verdict};
use crate::pipe::{self, Receiver};
use crate::replies::{Answer, Finished, Received};
use crate::service::foreign::Foreign;
use crate::source::Incoming;
use crate::state::{self, State, Store};
use crate::transfers::{Context, Outcome, Transfers, free};
use crate::vault::KeyVault;
use crate::{card, control, guardian, peer, receive};

mod note;

/// Held by the extension while it downloads; the app waits for it before it writes what arrives.
const LOCK: &str = "small.lock";
/// Where the extension leaves what it finished.
const DIR: &str = "small";

/// The least and most a `nse_budget` can be.
const BUDGET: (u64, u64) = (1 << 20, 25 << 20);
/// The time of a download the budget is made for, in seconds.
const BUDGET_SECONDS: u64 = 20;
/// Smaller downloads measure the latency, not the speed.
const MEASURED_MIN: u64 = 1 << 20;
/// What the process needs besides the one object it holds.
const HEADROOM: u64 = 6 << 20;
/// How long an answer may take to leave: the relay may never say that a phone took it.
const ANSWER: Duration = Duration::from_secs(5);
/// How often it looks whether the app has started.
const LOOK: Duration = Duration::from_millis(100);
/// The time between two cards that a new budget makes.
const CARD_APART: u64 = 24 * 3600;

/// One finished download, as the app takes it up.
#[derive(Serialize, Deserialize)]
struct Arrived {
    transfer: Id16,
    sender: PublicKey,
    manifest_hash: Hash32,
    at: u64,
    dir: PathBuf,
    names: Vec<String>,
    bytes: u64,
    /// Bytes per second, when the download measures it.
    speed: Option<u64>,
    /// Of a note: its [`NoteRecord`], sealed as the history is, in hex.
    #[serde(default)]
    note: Option<String>,
}

/// What the download wants, from the notice and the call.
pub(crate) struct Wanted<'a> {
    pub(crate) home: &'a Path,
    pub(crate) inbox: &'a Path,
    pub(crate) transfer: Id16,
    pub(crate) sender: PublicKey,
    pub(crate) bytes: u64,
    /// The notice counts no files: it is of a note.
    pub(crate) note: bool,
    pub(crate) vault: &'a dyn KeyVault,
    pub(crate) memory_limit: u64,
}

/// What the download did, kept when its time runs out.
#[derive(Default)]
pub(crate) struct Fetched {
    pub(crate) stored: Vec<PathBuf>,
    pub(crate) note: Option<NoteRecord>,
}

/// The exclusive lock of `path`, or `None` when another holds it.
fn try_take(home: &Path, name: &str) -> Option<File> {
    let file = private_options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(home.join(name))
        .ok()?;
    matches!(try_lock(&file), Ok(true)).then_some(file)
}

/// Whether a `Core` holds the home. The lock is given back at once: [`Lock::take`] waits that long.
fn app_runs(home: &Path) -> bool {
    Lock::take_now(home).is_err()
}

/// Whether the extension is downloading now.
pub(crate) fn busy(home: &Path) -> bool {
    home.join(LOCK).exists() && try_take(home, LOCK).is_none()
}

/// Downloads `wanted` for at most `limit` and returns sooner when the app starts. What is left half
/// done stays parked in the inbox, for the app.
pub(crate) async fn fetch(
    store: &crate::state::FileStore,
    wanted: &Wanted<'_>,
    limit: Duration,
    out: &mut Fetched,
) {
    let Some(_mine) = try_take(wanted.home, LOCK) else {
        return;
    };
    // The app is running, and receives by itself.
    if app_runs(wanted.home) {
        return;
    }
    let Ok(state) = store.load() else { return };
    if !may_write(&state, wanted) || wanted.bytes > state.nse_budget() {
        return;
    }
    let app = async {
        while !app_runs(wanted.home) {
            tokio::time::sleep(LOOK).await;
        }
    };
    // Cancelled only while it waits for the network: what writes files does not yield.
    tokio::select! {
        _ = download(&state, wanted, out) => {}
        () = app => {}
        () = tokio::time::sleep(limit) => {}
    }
}

/// Whether [`permissions::allow`] takes what is announced from the sender without asking.
fn may_write(state: &State, wanted: &Wanted<'_>) -> bool {
    let identity = hex::encode(wanted.sender);
    let Some(device) = state.devices.iter().find(|d| d.identity == identity) else {
        return false;
    };
    let people = permissions::people(state, wanted.inbox);
    let own = people.iter().find(|p| p.identity == wanted.sender);
    let places = Places {
        inbox: wanted.inbox,
        own: own.map_or(wanted.inbox, |p| &p.dir),
        folders: &state.folders,
    };
    let kind = if wanted.note { KIND_NOTE } else { KIND_FILES };
    let verdict = permissions::allow(device, kind, None, None, &places);
    matches!(verdict, Verdict::Accept(_))
}

/// Takes the objects of the transfer off the pipe, one at a time, as the receive loop does.
async fn download(state: &State, wanted: &Wanted<'_>, out: &mut Fetched) -> Result<(), Error> {
    let prekeys = state::prekey_ring(state)?;
    let tokens = receive::tokens_of(state);
    let (guardians, people) = (
        guardian::guardians_of(state),
        permissions::people(state, wanted.inbox),
    );
    let waiting = wanted.home.join("waiting");
    let ctx = Context {
        prekeys: &prekeys,
        own: state::device_id_of(state)?,
        tokens: &tokens,
        dir: wanted.inbox,
        mount: None,
        folders: &state.folders,
        free: &free,
        guardians: &guardians,
        people: &people,
        waiting: &waiting,
    };
    let mut active = Transfers::new(Received::open(wanted.home, state::now())?);
    let mut pipe = Receiver::open(state, Arc::default()).await?;
    let started = Instant::now();
    let largest = wanted.memory_limit.saturating_sub(HEADROOM);
    let mut bytes = Vec::new();
    loop {
        let Some(n) = pipe.next_of(&mut bytes, &wanted.transfer, largest).await? else {
            return Ok(());
        };
        // A first send is the app's, which asks.
        if n == 0 && !note::takes(&bytes, wanted, &ctx, &active, out)? {
            return Ok(());
        }
        let mut object = Incoming {
            transfer: wanted.transfer,
            n,
            bytes: std::mem::take(&mut bytes),
            pipe: true,
            pool: None,
            seen: None,
        };
        let outcome = active.serve(&object, &ctx, Instant::now());
        bytes = std::mem::take(&mut object.bytes);
        let done = match outcome? {
            Outcome::Done(names, size) => {
                record(wanted, &mut active, &names, size, started.elapsed(), out)?;
                true
            }
            other => matches!(other, Outcome::Note { .. }),
        };
        let mut answers = active.take_answers();
        answers.append(&mut active.take_copies());
        // A decline, or a transfer finished before: nothing else is to come.
        let over = done || (!active.is_active(&wanted.transfer) && !answers.is_empty());
        for answer in answers {
            // A lost answer is asked for again when the sender repeats its head.
            let _ = tokio::time::timeout(ANSWER, reply(state, &pipe, &answer)).await;
        }
        if over {
            return Ok(());
        }
    }
}

/// Writes down, synced, what finished: before the `ack` leaves.
fn record(
    wanted: &Wanted<'_>,
    active: &mut Transfers<'_>,
    names: &[String],
    size: u64,
    took: Duration,
    out: &mut Fetched,
) -> Result<(), Error> {
    let millis = u64::try_from(took.as_millis()).unwrap_or(u64::MAX).max(1);
    for done in active.received.take_fresh() {
        out.stored = names.iter().map(|n| done.dir.join(n)).collect();
        let arrived = Arrived {
            transfer: done.transfer,
            sender: done.sender,
            manifest_hash: done.manifest_hash,
            at: done.at,
            dir: done.dir,
            names: names.to_vec(),
            bytes: size,
            speed: (size >= MEASURED_MIN).then(|| size.saturating_mul(1000) / millis),
            note: None,
        };
        leave(wanted.home, &arrived)?;
    }
    Ok(())
}

/// Writes `arrived` where the app takes it up, synced.
fn leave(home: &Path, arrived: &Arrived) -> Result<(), Error> {
    let dir = home.join(DIR);
    create_private_dir_all(&dir)?;
    let path = dir.join(format!("{}.json", hex::encode(arrived.transfer)));
    let tmp = path.with_extension("tmp");
    let mut file = private_options()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&tmp)?;
    file.write_all(&serde_json::to_vec(arrived)?)?;
    file.sync_all()?;
    replace(&tmp, &path)?;
    Ok(sync_dir(&dir)?)
}

/// Sends an `ack`, a `chunk-retry` or a `decline` by the pipe.
async fn reply(state: &State, pipe: &Receiver, answer: &Answer) -> Result<(), Error> {
    let now = state::now();
    let peer = peer::find(state, &hex::encode(answer.to), now)?;
    let (envelope, head) = control::seal(state, &peer, &answer.reply, now)?;
    let target = pipe::target(state, &peer.prekey.identity, peer.token)?;
    let outbox = pipe.outbox();
    let to = Foreign::new(state).pipe_to(Some(&outbox), &target);
    let to = to.ok_or(Error::Relay(hf_transport_relay::ClientError::Closed))?;
    let (length, body) = (head.len() as u64, Cursor::new(head));
    to.send_object(&target.mailbox, &envelope, 0, &target.token, length, body)
        .await?;
    Ok(())
}

/// `20 s × speed`, within [`BUDGET`].
fn budget_of(speed: u64) -> u64 {
    speed
        .saturating_mul(BUDGET_SECONDS)
        .clamp(BUDGET.0, BUDGET.1)
}

impl State {
    /// [`State::nse_budget`], 8 MiB until a download measured the speed.
    #[must_use]
    pub fn nse_budget(&self) -> u64 {
        match self.nse_budget {
            0 => 8 << 20,
            budget => budget,
        }
    }
}

impl Core {
    /// Waits for the extension, if it is downloading, and lists what it left.
    pub(crate) async fn take_small(&self) {
        let home = self.inner.options.home.clone();
        while busy(&home) {
            tokio::time::sleep(LOOK).await;
        }
        let Ok(entries) = fs::read_dir(home.join(DIR)) else {
            return;
        };
        let mut speeds = Vec::new();
        for path in entries.flatten().map(|e| e.path()) {
            if path.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let read = fs::read(&path).ok();
            let arrived = read.and_then(|b| serde_json::from_slice::<Arrived>(&b).ok());
            let Ok(state) = self.inner.store.load() else {
                return;
            };
            if let Some(a) = arrived {
                let finished = Finished {
                    transfer: a.transfer,
                    sender: a.sender,
                    manifest_hash: a.manifest_hash,
                    at: a.at,
                    dir: a.dir,
                };
                speeds.extend(a.speed);
                match a.note {
                    Some(sealed) => self.take_note(&state, &sealed, &finished),
                    None => receive::filed(self, &state, a.names, a.bytes, &finished),
                }
                self.refill(&a.sender, true);
            }
            let _ = fs::remove_file(&path);
        }
        if !speeds.is_empty() {
            // Not saved, the next download measures it again.
            let _ = self.measured(&speeds).await;
        }
    }

    /// Averages `speeds` into the state, and replaces the card when the budget it announces is more
    /// than a quarter off and a day old.
    async fn measured(&self, speeds: &[u64]) -> Result<(), Error> {
        let _changes = self.inner.changes.lock().await;
        let mut state = self.inner.store.load()?;
        for &speed in speeds {
            state.nse_speed = match state.nse_speed {
                0 => speed,
                old => (old.saturating_mul(3).saturating_add(speed)) / 4,
            };
        }
        state.nse_budget = budget_of(state.nse_speed);
        let now = state::now();
        let Some(card) = state.card.as_deref() else {
            return self.inner.store.save(&state);
        };
        let card: Verified<_> =
            hf_crypto::verify::card(SignedCard::decode(&hex::decode(card)?)?, now)?;
        let said = card.nse_budget;
        let off = state.nse_budget.abs_diff(said) > said / 4;
        if said > 0 && off && now >= card.issued.saturating_add(CARD_APART) {
            card::replace_card(&mut state, now)?;
            return self.commit(&state);
        }
        self.inner.store.save(&state)
    }
}
