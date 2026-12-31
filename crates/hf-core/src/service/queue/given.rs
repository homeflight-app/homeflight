//! What the guardians took of the sends of this device: a cut hand-over goes on from there, and each gets
//! this device's `ack` once the target has it (wire.md §5.2 rule 5). And, on a guardian, what the targets of
//! its holds signed for senders that were off (rule 10).

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use hf_proto::common::{Hash32, Id16, PublicKey};
use hf_proto::holder::HoldInstructions;
use serde::{Deserialize, Serialize};

use crate::api::{Core, device_of};
use crate::control::Reply;
use crate::control::receipt::RECEIPT_MAX;
use crate::guardian::{LONGEST, person_holds, persons};
use crate::replies::{Answer, write};
use crate::service::queue::knobs::test_secs;
use crate::state::{self, State, Store};

/// The most `ack`s kept for devices that are off, and for one of them. What a guardian holds goes with its
/// target's or its time too, and a sender that never gets one sees its send expire.
const OWED: usize = 256;
const EACH: usize = 32;

/// How much later than a hold its send may expire: a sender takes that off for a guardian's clock.
const SKEW: u64 = 3600;

/// When a receipt goes to a sender that may be there: its own `ack` may come first.
const SETTLE: Duration = Duration::from_secs(10);

/// How long one that is being said is not said again: longer than a try takes.
const FLIGHT: Duration = Duration::from_mins(2);

/// How long after a receipt went it goes again, when its sender did not confirm it; twice as long each time,
/// up to [`AGAIN_MAX`].
const AGAIN: Duration = Duration::from_mins(1);
const AGAIN_MAX: Duration = Duration::from_hours(6);

/// The `ack`s owed, in the home.
const LIST: &str = "owed.json";

/// An `ack` owed.
#[derive(Clone, Serialize, Deserialize)]
struct Owed {
    /// The identity it goes to, hex.
    to: String,
    transfer: Id16,
    hash: Hash32,
    /// When nobody needs it any more, unix seconds.
    until: u64,
    /// The relation, when `to` is a person shared with this guardian: the target's identity, hex.
    of: Option<String>,
    /// What the target signed to this guardian, hex; none in this device's own `ack`.
    receipt: Option<String>,
    /// The identity the send is for, hex; empty when it is not known.
    #[serde(default)]
    target: String,
    /// It is a `cancel`: the send was withdrawn, its target is no device of this one any more.
    #[serde(default)]
    cancel: bool,
    /// How many times a receipt went since this device started.
    #[serde(skip)]
    went: u32,
    /// Not before.
    #[serde(skip)]
    next: Option<Instant>,
}

impl Owed {
    /// Whether `state` still has whom it goes to and whom the send is for.
    fn stands(&self, state: &State, now: u64) -> bool {
        if let Some(of) = &self.of {
            return person_holds::stands(state, &self.to, of, now);
        }
        let mine = |identity: &str| state.own_device(identity).is_some();
        if self.cancel {
            return mine(&self.to);
        }
        if self.receipt.is_some() {
            return mine(&self.to) && (self.target.is_empty() || mine(&self.target));
        }
        let mut devices = state.devices.iter();
        let there = devices.any(|d| d.identity == self.target && !d.ended_by_peer);
        let guards =
            || mine(&self.to) || persons::name_of_listed(state, &self.to, &self.target).is_some();
        there && guards()
    }
}

/// How long after the `went`th time a receipt goes again; in a debug build from the seconds in
/// `HF_TEST_OWED_SECS`.
fn again(went: u32) -> Duration {
    let first = test_secs("HF_TEST_OWED_SECS").unwrap_or(AGAIN);
    let twice = 2u32.saturating_pow(went.saturating_sub(1));
    first.saturating_mul(twice).min(AGAIN_MAX)
}

#[derive(Default)]
pub(crate) struct Given {
    /// The last object each guardian, in hex, took of a send. In memory: after a restart a hand-over starts
    /// again.
    taken: Mutex<HashMap<(String, Id16), u64>>,
    owed: Mutex<Vec<Owed>>,
    /// Where `owed` is kept, once [`Given::open`].
    list: OnceLock<PathBuf>,
}

impl Given {
    /// Takes up what `home` still owes. A list that does not read is none: what a guardian holds goes with
    /// its time too.
    pub(crate) fn open(&self, home: &Path) {
        let mut owed = self.owed();
        let path = home.join(LIST);
        let kept = fs::read(&path).ok();
        if self.list.set(path).is_ok()
            && let Some(kept) = kept.and_then(|kept| serde_json::from_slice(&kept).ok())
        {
            *owed = kept;
        }
    }

    fn owed(&self) -> MutexGuard<'_, Vec<Owed>> {
        self.owed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keeps what is owed now; what cannot be written is owed until the service ends.
    fn save(&self) {
        let owed = self.owed();
        if let (Some(path), Ok(list)) = (self.list.get(), serde_json::to_vec(&*owed)) {
            let _ = write(path, &list);
        }
    }

    /// `guardian` took everything of the send `id` up to the object `pos`.
    pub(crate) fn took(&self, guardian: &str, id: Id16, pos: u64) {
        let mut taken = self.taken.lock().unwrap_or_else(PoisonError::into_inner);
        taken.insert((guardian.to_owned(), id), pos);
    }

    /// The last object `guardian` took of the send `id`; 0 when it took none.
    pub(crate) fn last(&self, guardian: &str, id: Id16) -> u64 {
        let taken = self.taken.lock().unwrap_or_else(PoisonError::into_inner);
        let last = taken.get(&(guardian.to_owned(), id));
        last.copied().unwrap_or_default()
    }

    /// Forgets the send `id`, which ended.
    pub(super) fn forget(&self, id: Id16) {
        let mut taken = self.taken.lock().unwrap_or_else(PoisonError::into_inner);
        taken.retain(|(_, of), _| *of != id);
    }

    fn takers(&self, id: Id16) -> Vec<String> {
        let taken = self.taken.lock().unwrap_or_else(PoisonError::into_inner);
        let of = taken.keys().filter(|(_, of)| *of == id);
        of.map(|(guardian, _)| guardian.clone()).collect()
    }

    fn owe(&self, new: Owed) {
        let mut owed = self.owed();
        owed.retain(|o| (&o.to, o.transfer) != (&new.to, new.transfer));
        let theirs = owed.iter().filter(|o| o.to == new.to).count();
        // An order to delete does not push out another one.
        let each = if new.receipt.is_some() { EACH } else { OWED };
        let full = |o: &Owed| theirs < each || o.to == new.to;
        if (theirs >= each || owed.len() >= OWED)
            && let Some(oldest) = owed.iter().position(full)
        {
            owed.remove(oldest);
        }
        owed.push(new);
        drop(owed);
        self.save();
    }

    /// Keeps what `stays`, also on disk.
    fn retain(&self, stays: impl Fn(&Owed) -> bool) {
        let mut owed = self.owed();
        let before = owed.len();
        owed.retain(stays);
        let fewer = owed.len() < before;
        drop(owed);
        if fewer {
            self.save();
        }
    }

    /// The sender `from` knows that the target has `transfer`: it is owed no receipt of it. The order to delete
    /// that a guardian is owed stays.
    pub(crate) fn settled(&self, from: &PublicKey, transfer: Id16) {
        let from = hex::encode(from);
        self.retain(|o| o.receipt.is_none() || o.to != from || o.transfer != transfer);
    }

    /// What is owed to `peers` at `now`, which is `at`, and is not being said nor was said a short while ago. It
    /// stays in the list until [`Given::said`] or [`Given::settled`].
    fn due(&self, peers: &HashSet<String>, now: u64, at: Instant) -> Vec<Owed> {
        self.retain(|o| now < o.until);
        let mut owed = self.owed();
        let due = owed.iter_mut().filter(|o| peers.contains(&o.to));
        let due = due.filter(|o| o.next.is_none_or(|next| at >= next));
        due.map(|o| {
            o.next = Some(at + FLIGHT);
            o.clone()
        })
        .collect()
    }

    /// `what` was said at `at`, and `went` or not. Nothing confirms this device's own `ack`: it is over once it
    /// went. A receipt is only when its sender says so, or its time passes.
    fn said(&self, what: &Owed, went: bool, at: Instant) {
        let same = |o: &Owed| {
            (&o.to, o.transfer, o.hash, &o.receipt)
                == (&what.to, what.transfer, what.hash, &what.receipt)
        };
        if went && what.receipt.is_none() {
            return self.retain(|o| !same(o));
        }
        let mut owed = self.owed();
        if let Some(o) = owed.iter_mut().find(|o| same(o)) {
            o.went += u32::from(went);
            o.next = went.then(|| at + again(o.went));
        }
    }

    /// Who is asked about at the relay at `at`, each with its relation: people, who do not greet a guardian that
    /// is not theirs, and an own device that did not confirm its receipt.
    fn watched(&self, now: u64, at: Instant) -> HashSet<(String, Option<String>)> {
        self.retain(|o| now < o.until);
        let owed = self.owed();
        let due = owed.iter().filter(|o| o.of.is_some() || o.went > 0);
        let due = due.filter(|o| o.next.is_none_or(|next| at >= next));
        due.map(|o| (o.to.clone(), o.of.clone())).collect()
    }
}

impl Core {
    /// Forgets what is owed to a device or person that is gone from `state`, or of a send to one.
    pub(crate) fn purge_owed(&self, state: &State) {
        let (given, now) = (&self.inner.queue.given, state::now());
        // The service may not have started.
        given.open(&self.inner.options.home);
        given.retain(|o| o.stands(state, now));
    }

    /// Tells every guardian that has something of the send `id`, and `holders`, that its target has it.
    pub(crate) fn release(
        &self,
        id: Id16,
        holders: impl IntoIterator<Item = String>,
        hash: Hash32,
    ) {
        let given = &self.inner.queue.given;
        let sent = self.history().sent(&hex::encode(id));
        let target = sent.map(|r| device_of(&r.peer).to_owned());
        let target = target.unwrap_or_default();
        let mut to = given.takers(id);
        to.extend(holders);
        to.sort();
        to.dedup();
        for guardian in &to {
            given.owe(Owed {
                to: guardian.clone(),
                transfer: id,
                hash,
                until: state::now() + LONGEST,
                of: None,
                receipt: None,
                target: target.clone(),
                cancel: false,
                went: 0,
                next: None,
            });
        }
        self.release_owed(&to.into_iter().collect());
    }

    /// Keeps for each of `guardians` that the send `id` is withdrawn: one that is off has to hear it before it
    /// delivers to a device that was removed.
    pub(crate) fn owe_cancel(&self, id: Id16, guardians: impl IntoIterator<Item = String>) {
        for to in guardians {
            self.inner.queue.given.owe(Owed {
                to,
                transfer: id,
                hash: Hash32::default(),
                until: state::now() + LONGEST,
                of: None,
                receipt: None,
                target: String::new(),
                cancel: true,
                went: 0,
                next: None,
            });
        }
    }

    /// Keeps for the signer of `hold`, a `person` or an own device, what its target `signed` to this guardian.
    pub(crate) fn owe_receipt(
        &self,
        hold: &HoldInstructions,
        person: bool,
        hash: Hash32,
        signed: &[u8],
    ) {
        if signed.len() > RECEIPT_MAX {
            return;
        }
        let to = hex::encode(hold.sender);
        let target = hex::encode(hold.target.unverified().identity);
        self.inner.queue.given.owe(Owed {
            to: to.clone(),
            transfer: hold.transfer_id,
            hash,
            until: hold.hold_until.saturating_add(SKEW),
            of: person.then(|| target.clone()),
            receipt: Some(hex::encode(signed)),
            target,
            cancel: false,
            went: 0,
            next: None,
        });
        let core = self.clone();
        self.aside(async move {
            tokio::time::sleep(SETTLE).await;
            core.release_owed(&HashSet::from([to]));
        });
    }

    /// Gives those that the relay says are there what they are owed.
    pub(crate) async fn watch_owed(&self) {
        let mut there = HashSet::new();
        let watched = self.inner.queue.given.watched(state::now(), Instant::now());
        for (to, of) in watched {
            if (of.is_none() || self.inner.sharing.is_open())
                && let Ok(state) = self.inner.store.load()
                && let Ok(peer) = persons::find(&state, &to, of.as_deref(), state::now())
                && self.shows(&state, &peer).await
            {
                there.insert(to);
            }
        }
        self.release_owed(&there);
    }

    /// Sends the `ack`s owed to `peers`; one that does not go waits until its device is heard.
    pub(super) fn release_owed(&self, peers: &HashSet<String>) {
        for owed in self
            .inner
            .queue
            .given
            .due(peers, state::now(), Instant::now())
        {
            let to = hex::decode(&owed.to).ok();
            let Some(to) = to.and_then(|to| PublicKey::try_from(to).ok()) else {
                continue;
            };
            let (transfer, manifest_hash) = (owed.transfer, owed.hash);
            let signed = owed.receipt.as_ref().and_then(|r| hex::decode(r).ok());
            let reply = match signed {
                Some(signed) => Reply::Receipt {
                    transfer,
                    manifest_hash,
                    signed,
                },
                None if owed.cancel => Reply::Cancel { transfer },
                None => Reply::Ack {
                    transfer,
                    manifest_hash,
                },
            };
            let pipe = false;
            let answer = Answer { to, pipe, reply };
            let replier = self.replier().map(|replier| match &owed.of {
                Some(of) => replier.about(of.clone()),
                None => replier,
            });
            let core = self.clone();
            self.aside(async move {
                let went = match replier {
                    Some(replier) => replier.deliver(answer).await,
                    None => false,
                };
                core.inner.queue.given.said(&owed, went, Instant::now());
            });
        }
    }
}

#[cfg(test)]
mod removed_tests;
#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
