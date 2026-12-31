//! Taking up the sends a cut left running, and ending sends: expiring, giving up, forgetting the
//! spool and telling the other side a send is withdrawn.

use std::io::ErrorKind;

use crate::os_transfer;
use hf_delivery::{FailReason, SendState, WaitReason};
use hf_proto::common::{Id16, PublicKey};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::{home, tid};
use crate::api::{Core, device_of};
use crate::control::Reply;
use crate::error::Error;
use crate::guardian::{guardians_of, persons};
use crate::outgoing::Spool;
use crate::parked::KEPT_FULL;
use crate::peer::{self, Peer};
use crate::replies::{Answer, Replier};
use crate::service::links::Wire;
use crate::service::{set_state, tell};
use crate::state::{self, State, Store};

mod withdrawn;

pub(crate) use withdrawn::Told;
pub(super) use withdrawn::Withdrawn;

/// The tries to withdraw one send of a pair that ends, each over other connections.
const PARTING_TRIES: usize = 3;

impl Core {
    /// [`Core::withdraw`] for a pair that ends: `state` is the one from before, which still has it. Its end has
    /// the connections opened again, which may cut a try: that one is made once more over the new ones.
    pub(crate) fn withdraw_parting(&self, state: &State, id: Id16, peer: &str) {
        self.unmail(state.clone(), id, device_of(peer));
        let held = self.history().held_by(&hex::encode(id));
        for to in told_of_end(state, peer, held) {
            let Some(to) = hex::decode(to).ok().and_then(|to| to.try_into().ok()) else {
                continue;
            };
            let (core, state) = (self.clone(), state.clone());
            self.spare(async move {
                for _ in 0..PARTING_TRIES {
                    let Ok(links) = Wire::Service(core.inner.links.subscribe()).links().await
                    else {
                        return;
                    };
                    let Some(direct) = links.iroh() else { return };
                    let (messages, _) = mpsc::unbounded_channel();
                    let replier = Replier::new(state.clone(), direct, links.relay(), messages);
                    let (pipe, reply) = (false, Reply::Cancel { transfer: id });
                    if replier.deliver(Answer { to, pipe, reply }).await
                        || !core.other_round(Some(&links))
                    {
                        return;
                    }
                }
            });
        }
    }

    /// Ends the send `transfer` that `from` declined while nothing was waiting for its answer: the
    /// user of the other side may take a day to say no. A guardian's is [`Core::hold_declined`].
    pub(crate) async fn take_decline(self, from: PublicKey, transfer: Id16, reason: u64) {
        let (id, from) = (hex::encode(transfer), hex::encode(from));
        let mine = self
            .waiting()
            .into_iter()
            .any(|r| r.id == id && device_of(&r.peer) == from);
        if !mine {
            return self.hold_declined(&from, transfer, reason);
        }
        // The receiver's reason 3: no space.
        let ended = if reason == 3 {
            SendState::Failed(FailReason::NoSpace, state::now())
        } else {
            SendState::Declined(state::now())
        };
        set_state(&self, transfer, ended);
        self.halt(&id).await;
        let kept = reason == 3
            && Spool::open(&home(&self), transfer).is_ok_and(|spool| spool.is_half_there());
        if !kept {
            self.forget(transfer);
        }
    }

    /// `from` has room again for the send `transfer`, of which it kept what it had: it goes on.
    pub(crate) fn take_room(&self, from: &PublicKey, transfer: Id16) {
        if self.take_up(&hex::encode(from), transfer) {
            self.inner.queue.heard(from);
        }
    }

    /// Has the send `transfer` to the device `peer`, that found no space there, wait for its next try;
    /// `false` when it is no such send or what was sealed is not kept.
    pub(crate) fn take_up(&self, peer: &str, transfer: Id16) -> bool {
        if Spool::open(&home(self), transfer).is_err() {
            return false;
        }
        let now = state::now();
        let record = self.history().resume(&hex::encode(transfer), peer, now);
        if let Some(record) = &record {
            tell(self, record);
        }
        record.is_some()
    }

    /// Deletes the spools kept for a device without space that did not ask for more in time.
    pub(super) fn forget_full(&self, now: u64) {
        // Unlocked before the shell is told: it may ask for the list.
        let records = self.history().list(now);
        for record in records {
            if let SendState::Failed(FailReason::NoSpace, at) = record.state
                && now.saturating_sub(at) > KEPT_FULL.as_secs()
                && let Ok(id) = tid(&record.id)
            {
                let waited = self.waits_for_space(&record);
                self.forget(id);
                if waited {
                    // It does not go on any more: its phrase says so.
                    tell(self, &record);
                }
            }
        }
    }

    /// Sends `reply` once to each device of `to`, by identity, when the service has connections: a task for
    /// each.
    pub(crate) fn say_to(&self, to: Vec<String>, reply: &Reply) -> Vec<JoinHandle<()>> {
        let Some(replier) = self.replier() else {
            return Vec::new();
        };
        let to = to.into_iter().filter_map(|to| {
            Some(Answer {
                to: PublicKey::try_from(hex::decode(to).ok()?).ok()?,
                pipe: false,
                reply: reply.clone(),
            })
        });
        replier.post(to.collect())
    }

    /// What answers over the service's connections, when it has them.
    pub(super) fn replier(&self) -> Option<Replier> {
        let links = self.inner.links.borrow().clone()?;
        let state = self.inner.store.load().ok()?;
        // Nobody reads why it could not go: what the other side has goes stale by itself.
        let (messages, _) = mpsc::unbounded_channel();
        Some(Replier::new(state, links.iroh()?, links.relay(), messages))
    }

    /// Takes the sends a `stop` or a crash left running: one whose envelope was
    /// sealed waits again, whatever became of its files, any other failed.
    pub(crate) fn recover(&self) {
        for record in self.waiting() {
            let running = matches!(
                record.state,
                SendState::Preparing | SendState::Sending(_) | SendState::Retrying
            );
            if !running {
                continue;
            }
            let Some(claim) = self.claim(&record.id) else {
                continue;
            };
            let Ok(id) = tid(claim.id()) else { continue };
            if Spool::open(&home(self), id).is_ok() {
                set_state(self, id, SendState::Waiting(WaitReason::DeviceOn));
            } else {
                self.give_up(id);
            }
        }
    }

    pub(super) fn expire(&self, id: &str, now: u64) {
        let Ok(id) = tid(id) else { return };
        set_state(self, id, SendState::Expired(now));
        self.forget(id);
    }

    /// What `error`, before a try began, leaves of the send `id`. What the disk refuses now it may give at
    /// the next look: only a send whose files are gone, or whose device is, ends.
    pub(super) async fn cannot_try(&self, id: Id16, error: &Error) {
        // Whoever is removing its device ends it first, and has those who hold it let it go: given up here, it
        // would be passed over there.
        let _changes = self.inner.changes.lock().await;
        match error {
            Error::Io(e) if e.kind() == ErrorKind::NotFound => self.give_up(id),
            Error::Io(_) | Error::Json(_) => {
                set_state(self, id, SendState::Waiting(WaitReason::DeviceOn));
            }
            _ => self.give_up(id),
        }
    }

    /// The device the send `id` to `to` goes to. One sealed for a pair before the one there is now goes by
    /// this one: it is the same send, with the same id, so it cannot arrive twice.
    pub(super) fn peer_of(
        &self,
        state: &State,
        to: &str,
        id: Id16,
        spool: &mut Spool,
    ) -> Result<Peer, Error> {
        let peer = peer::find(state, device_of(to), state::now())?;
        let identity = hex::encode(peer.prekey.identity);
        let device = state.devices.iter().find(|d| d.identity == identity);
        if device.is_some_and(|d| spool.created() <= d.paired) && spool.tag(peer.token)? {
            // Whoever holds it has the one they may no longer take.
            let id = hex::encode(id);
            self.history().set_held_by(&id, None);
            self.history().set_mailed(&id, 0);
        }
        Ok(peer)
    }

    pub(super) fn give_up(&self, id: Id16) {
        set_state(self, id, SendState::Failed(FailReason::Other, state::now()));
        self.forget(id);
    }

    /// The id of the send `id` when it is the engine's to push: the system does not have it.
    pub(super) fn own(&self, id: &str) -> Result<Id16, ()> {
        let id = tid(id).map_err(|_| ())?;
        let lent = os_transfer::leased(&self.inner.options.home, id, state::now());
        if lent { Err(()) } else { Ok(id) }
    }

    /// [`Core::halt`] without the wait.
    pub(crate) fn stop_push(&self, id: &str) {
        if let Some(Some(task)) = self.inner.queue.active().get(id) {
            task.abort();
        }
    }

    /// Keeps what a late `ack` of the send `id` names.
    pub(crate) fn keep_hash_of(&self, id: Id16) {
        let spool = Spool::open(&home(self), id).ok();
        if let Some(hash) = spool.and_then(|spool| spool.manifest_hash()) {
            self.history().keep_hash(&hex::encode(id), hash);
        }
    }

    /// Deletes the spool of a send that ended, if it is still there.
    pub(crate) fn forget(&self, id: Id16) {
        self.inner.queue.spoken(id);
        self.keep_hash_of(id);
        if let Ok(spool) = Spool::open(&home(self), id) {
            // What cannot be removed now is pruned later.
            let _ = spool.remove();
        }
    }
}

/// Who is told that a send to `peer`, that `held` holds, is withdrawn: `peer` first.
fn told_of_end(state: &State, peer: &str, held: Option<String>) -> Vec<String> {
    let target = device_of(peer).to_owned();
    let mut to: Vec<String> = guardians_of(state).iter().map(hex::encode).collect();
    let listed = persons::listed(state, &target).into_iter();
    to.extend(listed.map(|(identity, _)| identity));
    to.extend(held);
    to.retain(|guardian| *guardian != target);
    to.sort();
    to.dedup();
    to.insert(0, target);
    to
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::sync::Arc;

    use hf_delivery::{Action, FailReason, SendState};

    use super::home;
    use crate::api::{Core, Direction, Event, EventSink, NoSurface, Options, Platform};
    use crate::history::Record;
    use crate::outgoing::Spool;
    use crate::state;
    use crate::vault::FileVault;

    struct Quiet;

    impl EventSink for Quiet {
        fn on_event(&self, _: Event) {}
    }

    /// The receiver may ask for the rest for two days: what was sealed is there as long.
    #[tokio::test]
    async fn what_found_no_space_is_kept_as_long_as_the_other_side_asks() {
        let tmp = tempfile::TempDir::new().unwrap();
        let core = Core::open(Options {
            home: tmp.path().to_owned(),
            platform: Platform::Linux,
            vault: Arc::new(FileVault::new(tmp.path().join("master.key"))),
            events: Arc::new(Quiet),
            inbox: tmp.path().join("inbox"),
            surface: Arc::new(NoSurface),
        })
        .unwrap();
        let (id, now) = ([7; 16], state::now());
        let spool = Spool::create(&home(&core), id, "big", 1, "b", now, now + 7 * 24 * 3600);
        let mut spool = spool.unwrap();
        spool.add(1, &[1]).unwrap();
        spool.add(2, &[2]).unwrap();
        spool.set_head(vec![1]).unwrap();
        // The head and a chunk of two.
        spool.note(0).unwrap();
        spool.note(1).unwrap();
        core.history().put(Record {
            id: hex::encode(id),
            direction: Direction::Sent,
            peer: "b".into(),
            peer_name: "b".into(),
            names: vec!["big".into()],
            bytes: 1,
            state: SendState::Failed(FailReason::NoSpace, now),
            updated: now,
            folder: None,
            path: None,
            outbox: None,
            note: None,
            action: Action::Show,
        });
        let shown = || {
            let sent = core.transfers().remove(0);
            (sent.phrase.key, sent.can_cancel)
        };
        core.forget_full(now + 47 * 3600);
        assert!(Spool::open(&home(&core), id).is_ok());
        core.clear_history().await.unwrap();
        assert_eq!(shown(), ("state.waiting_space".into(), true));
        // Nor does turning the history off take it.
        let on = core.settings();
        let off = crate::api::Settings {
            keep_history: false,
            ..on
        };
        core.set_settings(off).await.unwrap();
        assert_eq!(shown(), ("state.waiting_space".into(), true));
        core.set_settings(on).await.unwrap();
        core.forget_full(now + 49 * 3600);
        assert!(Spool::open(&home(&core), id).is_err());
        assert_eq!(shown(), ("state.failed_space".into(), false));
        let id = hex::encode(id);
        assert!(core.cancel(&id).await.is_err(), "nothing of it is left");
        core.clear_history().await.unwrap();
        assert_eq!(core.transfers(), []);
    }
}
