//! `push-registration` (§7.2 type 14, §11.2 rule 6): a phone lets its own PCs mint wake tokens for it,
//! so that one which has not heard from it for a day can still wake it.

use std::collections::HashSet;

use hf_crypto::ids::mailbox_id;
use hf_crypto::keys::{MailboxKey, Signer};
use hf_identity::TokenPolicy;
use hf_proto::common::{Ext, Id16, PublicKey};
use hf_proto::control::PushRegistration;
use hf_proto::identity::card::SignedCard;
use hf_proto::limits::{PUSH_REGISTRATION_MAX_VALID, RELATION_WAKE_TOKEN_LIFE};
use hf_proto::push::WakeScope;

use super::PushIdentity;
use super::refill::AGAIN;
use super::tokens::seal;
use crate::api::{Core, Platform};
use crate::control::Reply;
use crate::error::Error;
use crate::service::queue::Claim;
use crate::state::{self, Device, Registration, Relay, State, Store, StoredWakeToken};

/// A phone sends a new one when the last that reached a PC is older than this.
const STALE: u64 = 3 * 24 * 3600;

/// Wake tokens minted this long before a registration still count as handed over with it.
const SAME: u64 = 60;

/// What a PC got out of a registration.
pub(crate) enum Minted {
    Token(StoredWakeToken),
    /// Not now: the relay did not answer, or says too many.
    Later,
    /// Nothing to mint with.
    Never,
}

/// Whether `platform` (§3.3 key 4) is a phone's or a tablet's.
pub(crate) fn mobile(platform: u64) -> bool {
    matches!(platform, 4..=6)
}

/// The PCs a phone registers with: own devices only.
fn targets(state: &State) -> impl Iterator<Item = &Device> {
    state.own_devices().filter(|d| !mobile(d.platform))
}

/// The phone `from`, whose registration a PC takes: own devices only.
fn giver<'a>(state: &'a mut State, from: &str) -> Option<&'a mut Device> {
    let found = state.devices.iter_mut().find(|d| d.identity == from);
    found.filter(|d| d.is_own() && !d.ended_by_peer && mobile(d.platform))
}

/// The registration a PC may mint with for `device`, or plan to: own devices only. Unexpired, and
/// naming the mailbox that the phone's card names at that relay.
pub(crate) fn usable(device: &Device, now: u64) -> Option<&Registration> {
    let held = device.push_registration.as_ref();
    let held =
        held.filter(|r| device.is_own() && mobile(device.platform) && now < r.valid_until)?;
    let card = SignedCard::decode(&hex::decode(&device.card).ok()?).ok()?;
    let mut relays = card.unverified().relays.iter();
    relays
        .any(|e| e.origin == held.relay && hex::encode(e.mailbox) == held.mailbox)
        .then_some(held)
}

/// Keeps `new`, from the device `from`, if it is the newest of an own phone. An expired one is ignored.
fn accept(state: &mut State, from: &str, mut new: Registration, now: u64) -> bool {
    let Some(device) = giver(state, from) else {
        return false;
    };
    let held = device.push_registration.as_ref();
    let mut policy = TokenPolicy::desktop(now);
    if let Some(held) = held {
        policy.push_registration(now, held.issued, held.valid_until);
    }
    if new.valid_until <= now
        || new.issued < device.wake_from
        || !policy.push_registration(now, new.issued, new.valid_until)
    {
        return false;
    }
    let same_relay = held.filter(|h| h.relay == new.relay);
    new.push.keys_issued = same_relay.map_or(0, |h| h.push.keys_issued);
    // The tokens held wake the old push token, but for those handed over along with the new one,
    // which may arrive first: the ones minted within a minute of `issued`, both by the phone's clock.
    // An old one that survives is tried only after the newer ones.
    if held.is_some_and(|h| h.push.token != new.push.token) {
        let along = new.issued.saturating_add(RELATION_WAKE_TOKEN_LIFE);
        let along = along.saturating_sub(SAME);
        device.wake_tokens.retain(|t| t.expires >= along);
        device.woken_from(new.issued.saturating_sub(SAME), now);
    }
    device.push_registration = Some(new);
    true
}

/// The registration in a `push-registration`.
pub(crate) fn received(message: PushRegistration) -> Registration {
    Registration {
        push: PushIdentity {
            service: message.service,
            token: message.token,
            topic: message.topic,
            sandbox: message.environment == 2,
            platform: 0,
            keys_issued: 0,
        },
        mailbox: hex::encode(message.mailbox),
        relay: message.relay,
        issued: message.issued,
        valid_until: message.valid_until,
    }
}

/// The `push-registration` of `held`.
pub(crate) fn message(held: &Registration) -> PushRegistration {
    let mailbox = hex::decode(&held.mailbox).ok();
    PushRegistration {
        service: held.push.service,
        token: held.push.token.clone(),
        topic: held.push.topic.clone(),
        environment: if held.push.sandbox { 2 } else { 1 },
        mailbox: mailbox.and_then(|m| m.try_into().ok()).unwrap_or_default(),
        relay: held.relay.clone(),
        issued: held.issued,
        valid_until: held.valid_until,
        ext: Ext::default(),
    }
}

/// This phone's registration as of `now`; `None` without a push token or a relay.
fn own(state: &State, now: u64) -> Option<Registration> {
    let mailbox = MailboxKey::from_seed(&state::seed(&state.mailbox).ok()?);
    Some(Registration {
        push: state.push.clone()?,
        mailbox: hex::encode(mailbox_id(&mailbox.public())),
        relay: state.relay.as_ref()?.url.clone(),
        issued: now,
        valid_until: now + PUSH_REGISTRATION_MAX_VALID,
    })
}

/// Whether `device` is to be sent a registration at `now`.
fn due(device: &Device, now: u64) -> bool {
    // One that left right after the pairing may have found the pair not saved yet.
    let fresh = device.paired + AGAIN;
    device.registered == 0
        || now > device.registered + STALE
        || (device.registered < fresh && now >= fresh)
}

impl Core {
    /// On a phone, sends its registration to the PCs of `peers`, or all, that are due one and have
    /// its newest card, numbered `card`: it names the mailbox.
    pub(crate) async fn tell_registrations(&self, peers: Option<&HashSet<String>>, card: u64) {
        let Ok(state) = self.inner.store.load() else {
            return;
        };
        if !mobile(self.inner.options.platform as u64) || state.push.is_none() {
            return;
        }
        let now = state::now();
        let mut sends = self.inner.sends.lock().await;
        for device in targets(&state) {
            let due = device.card_told >= card
                && due(device, now)
                && peers.is_none_or(|peers| peers.contains(&device.identity));
            let name = format!("registration {}", device.identity);
            // The claim keeps it to one try at a time.
            if due && let Some(claim) = self.claim(&name) {
                sends.spawn(
                    self.clone()
                        .tell_registration(claim, device.identity.clone()),
                );
            }
        }
    }

    /// One try; one that does not arrive is tried again at the queue's next look.
    async fn tell_registration(self, claim: Claim, device: String) {
        let mut sent = None;
        let of = |state: &State| {
            let registration = own(state, state::now())?;
            sent = Some(registration.clone());
            let issued = registration.issued;
            Some((issued, Reply::PushRegistration(Box::new(registration))))
        };
        let reached = self.say(&device, of).await;
        let (Some(issued), Some(sent)) = (reached, sent) else {
            return;
        };
        let changes = self.inner.changes.lock().await;
        let Ok(mut state) = self.inner.store.load() else {
            return;
        };
        // One of a push token or a relay that changed meanwhile counts for nothing.
        let current = own(&state, issued)
            .is_some_and(|r| r.push.token == sent.push.token && r.relay == sent.relay);
        if let Some(told) = state.devices.iter_mut().find(|d| d.identity == device)
            && current
        {
            told.registered = issued;
            // Not saved, it is only sent once more.
            let _ = self.inner.store.save(&state);
        }
        drop((changes, claim));
    }

    /// Keeps the registration `from` sent, on a PC.
    pub(crate) async fn take_registration(self, from: PublicKey, registration: Box<Registration>) {
        let platform = self.inner.options.platform;
        if matches!(
            platform,
            Platform::Ios | Platform::IpadOs | Platform::Android
        ) {
            return;
        }
        let _changes = self.inner.changes.lock().await;
        let Ok(mut state) = self.inner.store.load() else {
            return;
        };
        if accept(&mut state, &hex::encode(from), *registration, state::now()) {
            // What cannot be saved now comes again with the next one.
            let _ = self.inner.store.save(&state);
        }
    }

    /// A wake token for the phone `peer`, minted from its registration and kept with its others.
    pub(crate) async fn mint_registered(&self, state: &State, peer: &str) -> Minted {
        match self.try_mint(state, peer).await {
            Ok(Some(token)) => Minted::Token(token),
            Err(Error::Relay(_) | Error::Io(_)) => Minted::Later,
            Ok(None) | Err(_) => Minted::Never,
        }
    }

    async fn try_mint(&self, state: &State, peer: &str) -> Result<Option<StoredWakeToken>, Error> {
        let now = state::now();
        let device = state.devices.iter().find(|d| d.identity == peer);
        let Some((device, held)) = device.and_then(|d| Some((d, usable(d, now)?))) else {
            return Ok(None);
        };
        let Ok(relation) = hex::decode(&device.relation)?.try_into() else {
            return Ok(None);
        };
        let Some(stored) = mint_with(self, state, held, peer, relation).await? else {
            return Ok(None);
        };
        let _changes = self.inner.changes.lock().await;
        let mut state = self.inner.store.load()?;
        // Removed while it was minted: nothing is written back.
        let Some(device) = state.devices.iter_mut().find(|d| d.identity == peer) else {
            return Ok(None);
        };
        device.wake_tokens.insert(0, stored.clone());
        self.inner.store.save(&state)?;
        Ok(Some(stored))
    }
}

/// A token for `relation` that wakes the phone `phone`, by its registration `held`.
pub(crate) async fn mint_with(
    core: &Core,
    state: &State,
    held: &Registration,
    phone: &str,
    relation: Id16,
) -> Result<Option<StoredWakeToken>, Error> {
    let now = state::now();
    let Ok(mailbox) = hex::decode(&held.mailbox)?.try_into() else {
        return Ok(None);
    };
    let mut policy = TokenPolicy::desktop(now);
    // The start-up comparison is the caller's: none for an own device, the gate for a person.
    policy.compared(now);
    policy.push_registration(now, held.issued, held.valid_until);
    let Some(expires) = policy.wake_token_expires(now, true) else {
        return Ok(None);
    };
    // The pin and `dev` are of this device's relay, and of no other.
    let pinned = state.relay.as_ref().filter(|r| r.url == held.relay);
    let relay = Relay {
        url: held.relay.clone(),
        dev: pinned.is_some_and(|r| r.dev),
        pin_cert: pinned.and_then(|r| r.pin_cert.clone()),
    };
    let scope = WakeScope::Relation { mailbox, relation };
    let token = seal(core, &held.push, &relay, Some(phone), scope, (now, expires)).await?;
    Ok(Some(StoredWakeToken {
        bytes: hex::encode(token.encode()),
        expires: token.expires,
    }))
}

#[cfg(test)]
mod tests;
