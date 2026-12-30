//! The guardian's side of a hold (wire.md §5.1, §5.2 rules 1 and 2): an own device asks this one to keep
//! a transfer for another own device. A hold comes from another device and is never trusted; it is kept
//! as it came, never opened, and never listed. [`deliver`] takes it to its target.

use std::path::Path;

use hf_crypto::envelope::open_hold;
use hf_crypto::keys::Signer;
use hf_proto::common::{Id16, PublicKey};
use hf_proto::holder::{HoldHead, HoldInstructions, ObjectZero};
use hf_proto::identity::card::{Card, SignedCard};
use hf_proto::limits::{CHUNK_OBJECT_MAX, HEAD_MAX};

use crate::api::Core;
use crate::card::GUARDS;
use crate::control::{self, Reply, Signed};
use crate::receive::tokens_of;
use crate::replies::{Answer, Replier};
use crate::source::Incoming;
use crate::state::Store as _;
use crate::state::{self, Device, State};
use crate::transfers::free;

mod deliver;
pub(crate) mod knows;
pub(crate) mod person_holds;
pub(crate) mod persons;
mod store;

pub(crate) use deliver::Turns;
use person_holds::Standing;
use store::Added;
pub(crate) use store::expire;

/// The most bytes all the holds together may promise.
const LIMIT: u64 = 10 * 1024 * 1024 * 1024;

/// What must stay free beyond the holds.
const MARGIN: u64 = 1024 * 1024 * 1024;

/// The longest a transfer is held.
pub(crate) const LONGEST: u64 = 7 * 24 * 3600;

/// The `decline` reasons.
pub(crate) const REFUSED: u64 = 2;
const NO_SPACE: u64 = 3;

/// The card of `device` when it says that device holds for others.
pub(crate) fn guardian_card(device: &Device) -> Option<Card> {
    let signed = SignedCard::decode(&hex::decode(&device.card).ok()?).ok()?;
    let card = signed.unverified();
    card.features.contains(&GUARDS).then(|| card.clone())
}

/// The identities of the own devices that hold for others.
pub(crate) fn guardians_of(state: &State) -> Vec<PublicKey> {
    let guards = state.own_devices().filter(|d| guardian_card(d).is_some());
    guards
        .filter_map(|d| hex::decode(&d.identity).ok()?.try_into().ok())
        .collect()
}

/// The bytes the guardian of the home `dir` can still promise.
pub(crate) fn room(dir: &Path) -> u64 {
    let spare = free(dir).saturating_sub(MARGIN);
    LIMIT.saturating_sub(store::promised(dir)).min(spare)
}

/// Whether `object` belongs to a hold, and so is dealt with here: stored, declined or dropped.
pub(crate) fn take(core: &Core, state: &State, object: &Incoming, replier: &Replier) -> bool {
    if object.n > 0 {
        return match store::add(core, object.transfer, object.n, &object.bytes) {
            Added::NoHold => false,
            Added::Kept => {
                confirm(core, object, replier);
                true
            }
            Added::Dropped(signer, reason) => {
                decline(replier, object, signer, object.transfer, reason);
                true
            }
        };
    }
    let Ok(ObjectZero::Hold(hold)) = ObjectZero::decode(&object.bytes) else {
        return cancelled(core, state, &object.bytes);
    };
    let now = state::now();
    let Some(instructions) = opened(state, &hold, now) else {
        return true;
    };
    if store::has(core, instructions.transfer_id) {
        confirm(core, object, replier);
        return true;
    }
    let head = hold.head.encode();
    // Read now: a relation or a pair may have ended since this round was opened.
    let fresh = core.inner.store.load().ok();
    let own = fresh
        .as_ref()
        .is_some_and(|s| two_of_mine(s, &instructions));
    let refused = match &fresh {
        Some(fresh) => refusal(core, fresh, &hold, &instructions, object, now),
        None => Some(REFUSED),
    };
    let reason = refused.or_else(|| {
        let kept = store::keep(core, &instructions, head, !own, now);
        kept.is_err().then_some(REFUSED)
    });
    if let Some(reason) = reason {
        let target = instructions.target.unverified().identity;
        let replier = replier.about(hex::encode(target));
        let transfer = instructions.transfer_id;
        decline(&replier, object, instructions.sender, transfer, reason);
    } else {
        confirm(core, object, replier);
    }
    true
}

/// Tells the signer of the hold `object` is of that it is kept, once all of it is (wire.md §5.2 rule 8).
/// Said again for whatever comes of it later: the one before may be lost.
fn confirm(core: &Core, object: &Incoming, replier: &Replier) {
    let transfer = object.transfer;
    let Some((hold, spool)) = store::whole(core, transfer) else {
        return;
    };
    let Some(manifest_hash) = spool.head_hash() else {
        return;
    };
    let answer = Answer {
        to: hold.sender,
        pipe: object.pipe,
        reply: Reply::Ack {
            transfer,
            manifest_hash,
        },
    };
    let target = hold.target.unverified().identity;
    drop(replier.about(hex::encode(target)).post(vec![answer]));
    // It may be there, or asleep: the queue's next look is far off.
    core.inner.queue.heard(&target);
}

/// Tells `signer` that the transfer it asked to be held is not.
fn decline(replier: &Replier, object: &Incoming, signer: PublicKey, transfer: Id16, reason: u64) {
    let answer = Answer {
        to: signer,
        pipe: object.pipe,
        reply: Reply::Decline { transfer, reason },
    };
    drop(replier.post(vec![answer]));
}

/// Deletes the hold `bytes` withdraws, when it is a `cancel` from its signer.
fn cancelled(core: &Core, state: &State, bytes: &[u8]) -> bool {
    let (Ok(ring), Ok(own)) = (state::prekey_ring(state), state::device_id_of(state)) else {
        return false;
    };
    let now = state::now();
    let mut tokens = tokens_of(state);
    tokens.extend(persons::cancel_tokens(state));
    let found = control::open_cancel(bytes, &ring, &own, &tokens, now);
    let Some((from, transfer)) = found else {
        return false;
    };
    let held = store::load(core, transfer).filter(|(hold, _)| hold.sender == from);
    held.is_some_and(|(_, spool)| spool.remove().is_ok())
}

/// Deletes the hold `reply` is about, when it is an `ack` from its signer or its target. What the target
/// `signed` is kept for the signer, who may be off (wire.md §5.2 rule 10).
pub(crate) fn acked(core: &Core, from: &PublicKey, reply: &Reply, signed: Option<&Signed>) {
    let Reply::Ack {
        transfer,
        manifest_hash,
    } = reply
    else {
        return;
    };
    // The signer knows by itself.
    core.inner.queue.given.settled(from, *transfer);
    if let Some((hold, spool)) = store::load(core, *transfer)
        && (*from == hold.sender || *from == hold.target.unverified().identity)
        // That one only says that a guardian keeps it.
        && spool.head_hash() != Some(*manifest_hash)
    {
        if *from != hold.sender
            && let Some(signed) = signed
        {
            let person = store::for_person(spool.dir());
            core.owe_receipt(&hold, person, *manifest_hash, &signed.manifest);
        }
        // What cannot be removed now goes when its time passes.
        let _ = spool.remove();
    }
}

/// The instructions of `hold`, when one of this device's prekeys opens them and they verify.
fn opened(state: &State, hold: &HoldHead, now: u64) -> Option<HoldInstructions> {
    let prekeys = state::prekey_ring(state).ok()?;
    let own = state::device_id_of(state).ok()?;
    open_hold(&hold.instructions, &prekeys, &own, now).ok()
}

/// The `decline` reason when the hold is not accepted.
fn refusal(
    core: &Core,
    state: &State,
    hold: &HoldHead,
    instructions: &HoldInstructions,
    object: &Incoming,
    now: u64,
) -> Option<u64> {
    let header = &hold.head.header;
    let most = instructions
        .objects
        .checked_sub(1)
        .and_then(|chunks| chunks.checked_mul(CHUNK_OBJECT_MAX))
        .and_then(|bytes| bytes.checked_add(HEAD_MAX));
    let own = two_of_mine(state, instructions);
    let ok = core.settings().guardian
        && (own || for_a_person(core, state, instructions, now))
        && instructions.transfer_id == header.transfer_id
        && instructions.transfer_id == object.transfer
        && header.chunk_count.checked_add(1) == Some(instructions.objects)
        && most.is_some_and(|most| instructions.total_bytes <= most)
        && u64::try_from(hold.head.encode().len())
            .is_ok_and(|head| head <= instructions.total_bytes)
        && instructions.hold_until <= now.saturating_add(LONGEST);
    if !ok {
        return Some(REFUSED);
    }
    let (mut promised, missing) = store::reserved(core);
    let people = store::of_people(core);
    let total = instructions.total_bytes;
    if own {
        // What people have is not taken from the user's own devices.
        promised = promised.saturating_sub(people.iter().map(|(_, size)| size).sum());
    } else {
        let sender = &instructions.sender;
        let over_relay =
            object.pipe && total > core.inner.sharing.daily().left(sender, state::now());
        if over_relay || !person_holds::within_caps(&people, sender, total) {
            return Some(NO_SPACE);
        }
    }
    let free = free(&core.inner.options.home);
    (!fits(total, promised, missing, free)).then_some(NO_SPACE)
}

/// Whether a person shared with this PC asks it to hold for the phone that shared them, and it serves
/// people now (§3.5 rule 7).
fn for_a_person(core: &Core, state: &State, instructions: &HoldInstructions, now: u64) -> bool {
    let target = instructions.target.unverified().identity;
    core.inner.sharing.is_open()
        && person_holds::standing(state, &instructions.sender, &target, now) == Standing::Live
}

/// Whether the signer and the target are two different own devices, neither of them this one.
fn two_of_mine(state: &State, instructions: &HoldInstructions) -> bool {
    let signer = hex::encode(instructions.sender);
    let target = hex::encode(instructions.target.unverified().identity);
    let own = state::identity_key(state).map(|key| hex::encode(key.public()));
    own.is_ok_and(|own| signer != own && target != own)
        && signer != target
        && state.own_device(&signer).is_some()
        && state.own_device(&target).is_some()
}

/// The instructions of the hold of `transfer`, when this device keeps one.
pub(crate) fn instructions(core: &Core, transfer: Id16) -> Option<HoldInstructions> {
    store::load(core, transfer).map(|(hold, _)| hold)
}

/// Whether `total` more bytes fit: `held` are promised to holds, `pending` of them not yet on disk.
fn fits(total: u64, held: u64, pending: u64, free: u64) -> bool {
    let spare = free.saturating_sub(MARGIN).saturating_sub(pending);
    total <= LIMIT.saturating_sub(held).min(spare)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::{LIMIT, MARGIN, fits, guardians_of};
    use crate::state::{self, Device, PairKind, State};
    use hf_crypto::keys::Signer;

    #[test]
    fn a_person_whose_card_guards_is_not_a_guardian_of_mine() {
        let now = state::now();
        let mut peer = crate::card::tests::state_at(now);
        crate::card::next_card(&mut peer, now, Some(MARGIN)).unwrap();
        let identity = state::identity_key(&peer).unwrap().public();
        let mut state = State::default();
        state.devices.push(Device {
            identity: hex::encode(identity),
            card: peer.card.unwrap(),
            ..Device::default()
        });
        assert_eq!(guardians_of(&state), [identity]);
        state.devices[0].kind = PairKind::Person;
        assert!(guardians_of(&state).is_empty());
    }

    #[test]
    fn the_limit_and_the_free_space_both_count() {
        assert!(fits(LIMIT, 0, 0, u64::MAX));
        assert!(!fits(LIMIT + 1, 0, 0, u64::MAX));
        assert!(!fits(2, LIMIT - 1, 0, u64::MAX));
        assert!(fits(5, 0, 0, MARGIN + 5));
        assert!(!fits(6, 0, 0, MARGIN + 5));
        assert!(!fits(5, 1, 1, MARGIN + 5));
        assert!(!fits(1, u64::MAX, u64::MAX, 0));
    }
}
