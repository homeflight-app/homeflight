//! A send whose target is off: it is handed to a guardian, which
//! delivers it when the target is back. This device keeps its spool all the same, and only the target's
//! `ack` makes the send delivered. A guardian holds it once it said so, now or later, and until it
//! declines: its silence means nothing.

use std::time::Duration;

use hf_crypto::envelope::seal_hold;
use hf_crypto::ids::device_id;
use hf_crypto::keys::Signer;
use hf_delivery::plan::{Route, plan};
use hf_delivery::{SendState, WaitReason};
use hf_proto::common::{Ext, Hash32, Id16, PublicKey};
use hf_proto::envelope::header::Head;
use hf_proto::holder::{HoldHead, HoldInstructions};
use hf_proto::identity::card::SignedCard;
use tokio::time::Instant;

use crate::api::{Core, device_of};
use crate::control::{self, Reply};
use crate::error::Error;
use crate::guardian::{self, LONGEST, persons};
use crate::links::{self, Link, RelayPipe, Replies};
use crate::outgoing::Spool;
use crate::peer::{self, Peer};
use crate::pipe;
use crate::service::links::Wire;
use crate::service::set_state;
use crate::state::{self, Device, State, Store};

/// How long a guardian that took every object has to say whether it keeps them, before the next one is
/// asked; what it says later counts too.
const HEARING: Duration = Duration::from_secs(5);

/// The times a guardian may take a send and say nothing before it counts as declined.
const SILENCES: u8 = 3;

/// How long a guardian that took the first object has to decline it, when it may not know the target.
const DOUBT: Duration = Duration::from_secs(1);

/// How long a guardian that declined is not asked again for the same target; less when it may only not
/// have been paired with it.
const REFUSED: u64 = 24 * 3600;
const STRANGER: u64 = 3600;

/// How far behind this device's clock a guardian's may be: it refuses a hold of more than [`LONGEST`]
/// by its own.
const SKEW: u64 = 3600;

impl Core {
    /// The guardian that holds the send `id`, while it is an own device or a listed guardian of its
    /// target: its identity and its name.
    pub(crate) fn holder(&self, state: &State, id: Id16) -> Option<(String, String)> {
        let id = hex::encode(id);
        let held_by = self.history().held_by(&id)?;
        let sent = self.history().list(state::now());
        let peer = &sent.iter().find(|r| r.id == id)?.peer;
        let name = guardian_name(state, &held_by, device_of(peer))?;
        Some((held_by, name))
    }

    /// Takes the `ack` by which a guardian says that it keeps all of a send, also one that comes long
    /// after the hand-over. It names the hash of the head; the target's names the manifest's.
    /// The target's own is of a send that found no space there, when it got the rest another way: it is
    /// taken up again.
    pub(crate) fn take_kept(&self, from: &PublicKey, transfer: Id16, hash: Hash32) {
        self.take_room(from, transfer);
        let (id, from) = (hex::encode(transfer), hex::encode(from));
        let Some(sent) = self.waiting().into_iter().find(|r| r.id == id) else {
            return;
        };
        let spool = Spool::open(&self.home(), transfer);
        let target = device_of(&sent.peer);
        if from == target || spool.ok().and_then(|s| s.head_hash()) != Some(hash) {
            return;
        }
        let state = self.inner.store.load().unwrap_or_default();
        let Some(name) = guardian_name(&state, &from, target) else {
            return;
        };
        let knows = &self.inner.queue.knows;
        knows.said(&from, target, true, state::now());
        if self.holder(&state, transfer).is_some() {
            return;
        }
        self.history().set_held_by(&id, Some(&from));
        // One being pushed, or that rests until tomorrow, goes on as it is.
        if matches!(sent.state, SendState::Waiting(why) if !matches!(why, WaitReason::QuotaToday(_)))
        {
            set_state(self, transfer, SendState::HeldBy(name));
        }
    }

    /// The guardian `from` declines the send `transfer`, at the hand-over or later: it is not asked
    /// again for that target, and what it held waits here for another way.
    pub(super) fn hold_declined(&self, from: &str, transfer: Id16, reason: u64) {
        let id = hex::encode(transfer);
        let Some(sent) = self.waiting().into_iter().find(|r| r.id == id) else {
            return;
        };
        let state = self.inner.store.load().unwrap_or_default();
        let target = device_of(&sent.peer);
        if guardian_name(&state, from, target).is_none() {
            return;
        }
        self.leave_alone(from, target, reason);
        let held_by = self.history().held_by(&id);
        if held_by.as_deref() == Some(from) {
            self.history().set_held_by(&id, None);
            if matches!(sent.state, SendState::HeldBy(_)) {
                set_state(self, transfer, SendState::Waiting(WaitReason::DeviceOn));
            }
        }
        // It waits for this device again: the target may be there.
        self.inner.queue.heard_hex(target);
    }

    /// Does not ask `guardian`, which declined for `reason`, about `target` for a while.
    fn leave_alone(&self, guardian: &str, target: &str, reason: u64) {
        let (queue, now) = (&self.inner.queue, state::now());
        let known = queue.knows.held(guardian, target, now) == Some(true);
        let stranger = reason == guardian::REFUSED && !known;
        let rest = if stranger { STRANGER } else { REFUSED };
        queue.refuse(guardian, target, now + rest);
    }

    /// Tells where the send `id` is while its target `peer` is off, handing it to a guardian when none
    /// holds it; whether that was done now.
    pub(crate) async fn target_off(
        &self,
        state: &State,
        peer: &Peer,
        id: Id16,
        spool: &mut Spool,
    ) -> bool {
        if let Some((_, name)) = self.holder(state, id) {
            spool.tell(SendState::HeldBy(name));
            return false;
        }
        spool.tell(waiting(spool));
        // A hold of another device is not handed on.
        !spool.is_hold() && self.hand_over(state, peer, id, spool).await
    }

    /// Hands the send to the guardians that can take it until one says that it keeps it; whether one
    /// did.
    async fn hand_over(&self, state: &State, peer: &Peer, id: Id16, spool: &mut Spool) -> bool {
        let target = hex::encode(peer.prekey.identity);
        let asked = self.plan_guarded(state, &target, spool.bytes()).await;
        let Ok((mut input, guards)) = asked else {
            return false;
        };
        let states = std::mem::take(&mut input.guardians);
        let mut found: Vec<_> = guards.into_iter().zip(states).collect();
        found.sort_by_key(|(guard, _)| !guard.sure);
        // One at a time, so that the plan's name is never taken for another of the same name.
        for (guard, guardian) in found {
            input.guardians = vec![guardian];
            if !matches!(plan(&input).route, Route::Guardian(_)) {
                continue;
            }
            let queue = &self.inner.queue;
            let identity = &guard.identity;
            let first = if queue.silences(identity, id, 0) > 0 {
                HEARING
            } else if guard.sure {
                Duration::ZERO
            } else {
                DOUBT
            };
            let handing = Handing::new(self, id);
            let given = self.give(state, &guard.peer, peer, id, spool, first).await;
            drop(handing);
            // Whatever cut it: `take_kept` heard the guardian.
            if self.holder(state, id).is_some() {
                return true;
            }
            match given {
                Ok(()) if queue.silences(identity, id, 1) >= SILENCES => {
                    queue.refuse(identity, &target, state::now() + REFUSED);
                }
                Err(Error::Declined(reason)) => self.leave_alone(identity, &target, reason),
                _ => {}
            }
        }
        false
    }

    /// Sends every object to `guardian`, from the first, until it says that it keeps them all: one that
    /// has them says so of the first, which is given `first` for it. `Ok` too when it took them and
    /// said nothing.
    async fn give(
        &self,
        state: &State,
        guardian: &Peer,
        target: &Peer,
        id: Id16,
        spool: &mut Spool,
        first: Duration,
    ) -> Result<(), Error> {
        let hold = hold_head(state, guardian, target, id, spool)?;
        let wire = Wire::Service(self.inner.links.subscribe());
        let replies = Replies::new(self.inner.control.subscribe());
        let to = pipe::target(state, &guardian.prekey.identity, guardian.token)?;
        let moved = spool.moved().clone();
        let mut pipe = RelayPipe::new(to, id, wire.clone(), replies.clone(), moved.clone());
        let usual = Duration::ZERO;
        let mut direct = links::direct(state, guardian, id, wire, replies, moved, usual);
        let (given, to) = (
            &self.inner.queue.given,
            hex::encode(guardian.prekey.identity),
        );
        let last = spool.len() as u64;
        // The head, and on from what it took last, that one included: it may not have been stored.
        let mut from = given.last(&to, id).max(1);
        let mut next = Some(0);
        while let Some(pos) = next {
            let (n, bytes) = match pos {
                0 => (0, hold.clone()),
                _ => spool.object_at(pos)?,
            };
            let sent = match direct.as_mut() {
                Some(link) => link.send(n, bytes.clone()).await.is_ok(),
                None => false,
            };
            if !sent {
                direct = None;
                pipe.send(n, bytes).await?;
            }
            given.took(&to, id, if pos == 0 { given.last(&to, id) } else { pos });
            // The push is not stalled.
            spool.moved().send_modify(|_| {});
            // Between objects too: the answers kept for a send that is busy are few.
            let wait = match pos {
                _ if pos == last => HEARING,
                0 => first,
                _ => Duration::ZERO,
            };
            let kept = spool.head_hash();
            if let Some(said) = answer(state, guardian, (id, kept), &mut pipe, wait).await {
                if matches!(said, Err(Error::Declined(_))) {
                    given.took(&to, id, 0);
                }
                return said;
            }
            next = match pos {
                0 if from <= last => Some(from),
                // It took all that was left and does not have it all: once more, from the first.
                _ if pos >= last && from > 1 => {
                    from = 1;
                    Some(1)
                }
                _ => Some(pos + 1).filter(|next| *next <= last),
            };
        }
        given.took(&to, id, 0);
        Ok(())
    }
}

/// Marks a send as being handed over, until dropped.
struct Handing(Core, Id16);

impl Handing {
    fn new(core: &Core, id: Id16) -> Self {
        core.inner.queue.handing().insert(id);
        Handing(core.clone(), id)
    }
}

impl Drop for Handing {
    fn drop(&mut self) {
        self.0.inner.queue.handing().remove(&self.1);
    }
}

/// What the user calls `device`, as the forecast names a guardian.
fn name_of(device: &Device) -> String {
    device.shown_name().to_owned()
}

/// The name of `guardian` when it may hold what goes to `target`, both hex: an own device, or one that
/// person listed.
pub(super) fn guardian_name(state: &State, guardian: &str, target: &str) -> Option<String> {
    let own = state.own_device(guardian).map(name_of);
    own.or_else(|| persons::name_of_listed(state, guardian, target))
}

/// What a send waits for while its target is off.
fn waiting(spool: &Spool) -> SendState {
    SendState::Waiting(if spool.delivered() > spool.len() as u64 {
        WaitReason::Confirmation
    } else {
        WaitReason::DeviceOn
    })
}

/// Object 0 of the hold: the plain head and the instructions, which only `guardian` can open.
fn hold_head(
    state: &State,
    guardian: &Peer,
    target: &Peer,
    id: Id16,
    spool: &mut Spool,
) -> Result<Vec<u8>, Error> {
    let key = state::identity_key(state)?;
    let device = peer::resolve(&state.devices, &hex::encode(target.prekey.identity))?;
    let instructions = HoldInstructions {
        transfer_id: id,
        sender: key.public(),
        target: SignedCard::decode(&hex::decode(&device.card)?)?,
        send_token: target.token,
        hold_until: spool.expires().min(state::now() + LONGEST - SKEW),
        objects: 1 + spool.len() as u64,
        total_bytes: spool.bytes(),
        holder: device_id(&guardian.prekey.identity),
        ..HoldInstructions::default()
    };
    let hold = HoldHead {
        instructions: seal_hold(&instructions, &key, guardian.prekey.signed())?,
        head: Head::receive(&spool.head()?)?,
        ext: Ext::default(),
    };
    Ok(hold.encode())
}

/// What `guardian` says of the transfer `id` within `wait`: that it keeps it, by the hash `kept`, or
/// that it declines it.
async fn answer(
    state: &State,
    guardian: &Peer,
    (id, kept): (Id16, Option<Hash32>),
    link: &mut RelayPipe,
    wait: Duration,
) -> Option<Result<(), Error>> {
    let deadline = Instant::now() + wait;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let bytes = link.reply(left).await?;
        match control::open(state, &bytes, state::now()) {
            Ok((from, _)) if from != guardian.prekey.identity => {}
            Ok((_, Reply::Decline { transfer, reason })) if transfer == id => {
                return Some(Err(Error::Declined(reason)));
            }
            Ok((
                _,
                Reply::Ack {
                    transfer,
                    manifest_hash,
                },
            )) if transfer == id && Some(manifest_hash) == kept => {
                return Some(Ok(()));
            }
            _ => {}
        }
    }
}
