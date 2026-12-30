//! Two taps, for an iPhone sender with no other route: the receiver is woken to
//! open the app, the watch on it wakes the sender, and the sender taps to deliver.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use hf_delivery::plan::{PlanInput, Route, plan};
use hf_delivery::{SendState, WaitReason};
use hf_proto::common::Id16;
use serde::{Deserialize, Serialize};

use super::incoming;
use super::notice::notice;
use super::wake::Wake;
use crate::api::{Core, Event};
use crate::error::Error;
use crate::fsx::{private_options, replace};
use crate::history::finished;
use crate::outgoing::Spool;
use crate::peer::Peer;
use crate::send::Via;
use crate::service::set_state;
use crate::state::{self, State};

/// The file of the home that counts the rounds: an iPhone kills the app between taps.
const TAPS: &str = "two_taps.json";
/// The most times the receiver is woken for one send.
const ROUNDS: u32 = 3;
/// The least time between two rounds that nobody answered, in seconds.
const APART: u64 = 600;
/// `wake-notice` key 5: two taps.
const TWO_TAPS: u64 = 4;

#[derive(Clone, Default, Serialize, Deserialize)]
struct Taps {
    peer: String,
    rounds: u32,
    /// When the last round woke the receiver.
    at: u64,
    /// The receiver came since: the sender was asked to tap.
    ready: bool,
    /// The wake of the last round was of this send, not of another that shares it.
    #[serde(default)]
    own: bool,
    /// The receiver gave a sign after it: no other send waits for it.
    #[serde(default)]
    spent: bool,
}

/// By transfer id, hex.
type Log = BTreeMap<String, Taps>;

/// Whether the send `id` of the home `home` goes by two taps.
pub(super) fn is_two_taps(home: &Path, id: &str) -> bool {
    read(home).contains_key(id)
}

/// Empty when there is none or it does not read: the worst of it is three rounds more.
fn read(home: &Path) -> Log {
    let text = fs::read(home.join(TAPS)).ok();
    text.and_then(|t| serde_json::from_slice(&t).ok())
        .unwrap_or_default()
}

impl Core {
    /// The push of a send to a sleeping phone, by two taps when the plan has no other route.
    pub(crate) async fn push_sleeping(
        &self,
        state: &State,
        peer: &Peer,
        id: Id16,
        spool: &mut Spool,
        input: &PlanInput,
        rest: &mut Option<SendState>,
    ) -> Result<(), Error> {
        let identity = hex::encode(peer.prekey.identity);
        // A person not accepted is never woken.
        if plan(input).route != Route::TwoTaps || state.trusted_device(&identity).is_none() {
            return self.push_asleep(state, peer, id, spool, input, rest).await;
        }
        let direct = self.push_by(&Via::Direct, state, peer, id, spool).await;
        let unanswered = matches!(direct, Err(Error::Iroh(_) | Error::Relay(_)));
        if unanswered && spool.delivered() <= spool.len() as u64 {
            // An error is of this device, as a full disk: the send stays and the next look tries again.
            let _ = self.tap_round(state, peer, id).await;
            *rest = Some(SendState::Waiting(WaitReason::OpensApp));
        }
        direct
    }

    /// Wakes the receiver for a new round when one is due: the first, one after the sender was asked
    /// to tap, or one [`APART`] after a wake that brought nothing. After [`ROUNDS`], both are asked
    /// to open the app.
    async fn tap_round(&self, state: &State, peer: &Peer, id: Id16) -> Result<(), Error> {
        let _turn = self.inner.queue.wakes.lock().await;
        let identity = hex::encode(peer.prekey.identity);
        let listed = hex::encode(id);
        let now = state::now();
        let mut log = read(&self.inner.options.home);
        let mut taps = log.get(&listed).cloned().unwrap_or_default();
        taps.peer.clone_from(&identity);
        let waits = taps.own || !taps.spent;
        if !taps.ready && taps.rounds > 0 && waits && now < taps.at + APART {
            return Ok(());
        }
        if taps.rounds >= ROUNDS {
            self.ask_both(&listed);
            return Ok(());
        }
        // Two sends to one phone share a wake nobody answered.
        let shared = log
            .values()
            .filter(|t| !taps.ready && t.peer == identity && t.rounds > 0)
            .filter(|t| !t.ready && !t.spent)
            .map(|t| t.at)
            .find(|at| now < at + APART);
        let before = taps.clone();
        taps.rounds += 1;
        taps.at = shared.unwrap_or(now);
        taps.ready = false;
        taps.own = shared.is_none();
        taps.spent = false;
        // Kept before the call: a crash during it does not ring twice.
        log.insert(listed.clone(), taps);
        self.save_taps(&mut log)?;
        if before.rounds > 0 {
            // The watch fired or was lost: without its token it is posted again.
            self.change_peer(&identity, |state, at| state.devices[at].watch_token = None)
                .await?;
        }
        if shared.is_some() {
            return Ok(());
        }
        let notice = notice(state, peer, id, TWO_TAPS, &self.said_of(id)?)?;
        let mut wakes = self.wake_log();
        let rang = self.ring(state, peer, notice, &mut wakes.held).await?;
        self.save_wakes(&mut wakes)?;
        if matches!(rang, Wake::Cannot) {
            // Nothing rang: not a round, though the watch still says when the receiver is there.
            log.insert(listed, before);
            self.save_taps(&mut log)?;
        }
        Ok(())
    }

    /// [`Core::spend`] for the rounds, under the same turn.
    pub(super) fn spend_rounds(&self, peer: &str, at: u64) -> bool {
        let mut log = read(&self.inner.options.home);
        let mut any = false;
        for taps in log.values_mut() {
            if taps.peer == peer && taps.at <= at && !taps.spent {
                taps.spent = true;
                any = true;
            }
        }
        if any {
            let _ = self.save_taps(&mut log);
        }
        any
    }

    /// The watch of a two-tap send fired: the sender is needed.
    pub(crate) async fn ready_to_tap(&self, payload: &[u8]) {
        let store = self.inner.store.clone();
        let vault = Arc::clone(&self.inner.options.vault);
        let Some(id) = incoming::ready(&store, vault, payload, state::now()) else {
            return;
        };
        let _turn = self.inner.queue.wakes.lock().await;
        let mut log = read(&self.inner.options.home);
        if let Some(taps) = log.get_mut(&hex::encode(id)) {
            taps.ready = true;
            // Not saved, the next round only waits longer.
            let _ = self.save_taps(&mut log);
            set_state(self, id, SendState::NeedsYou);
        }
    }

    /// Marks the send as one that only goes with both apps open, and tells the shell.
    fn ask_both(&self, id: &str) {
        // The list is unlocked before the shell is called.
        let record = self.history().ask_both(id, state::now());
        if let Some(record) = record {
            let event = Event::Transfer(self.told(&record));
            self.inner.options.events.on_event(event);
        }
    }

    fn taps_path(&self) -> PathBuf {
        self.inner.options.home.join(TAPS)
    }

    /// Saves `log` without the sends that have ended.
    fn save_taps(&self, log: &mut Log) -> Result<(), Error> {
        let records = self.history().list(state::now());
        log.retain(|id, _| records.iter().any(|r| r.id == *id && !finished(&r.state)));
        let path = self.taps_path();
        let tmp = path.with_extension("tmp");
        let mut file = private_options()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp)?;
        file.write_all(&serde_json::to_vec(log)?)?;
        file.sync_all()?;
        Ok(replace(&tmp, &path)?)
    }
}
