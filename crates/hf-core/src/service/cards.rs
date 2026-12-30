//! This device's card, sent to the paired devices until each `ack`s the newest, and theirs, kept.

use std::collections::HashSet;
use std::time::Duration;

use hf_crypto::verify;
use hf_proto::common::PublicKey;
use hf_proto::identity::card::SignedCard;
use hf_proto::identity::prekey::SignedPrekey;

use crate::api::{Core, Event};
use crate::control::Reply;
use crate::names;
use crate::peer;
use crate::relations;
use crate::service::queue::Claim;
use crate::service::relations::{Receipt, What, ack};
use crate::state::{self, State, Store};

/// How long after the first try of a card the second goes.
const CARD_AGAIN: Duration = Duration::from_secs(4);

impl Core {
    /// Sends this device's card to the devices of `peers`, or all, that do not have the newest, and
    /// again to those that have not `ack`ed it.
    pub(crate) async fn tell_cards(&self, peers: Option<&HashSet<String>>) {
        // Here, as both go at the same looks.
        self.tell_relations(peers).await;
        self.tell_guardians(peers).await;
        self.tell_rotations(peers).await;
        self.tell_pending(peers).await;
        let Ok(state) = self.inner.store.load() else {
            return;
        };
        let Some((seq, _)) = own_card(&state) else {
            return;
        };
        let mut sends = self.inner.sends.lock().await;
        for device in &state.devices {
            let due = self.to_say(device, What::Card, seq)
                && peers.is_none_or(|peers| peers.contains(&device.identity));
            // The claim keeps it to one try at a time.
            if due && let Some(claim) = self.claim(&format!("card {}", device.identity)) {
                let card = self
                    .clone()
                    .tell_card(claim, device.identity.clone(), false);
                let (core, device) = (self.clone(), device.identity.clone());
                sends.spawn(async move {
                    _ = card.await;
                    core.card_again(device).await;
                });
            }
        }
        drop(sends);
        self.tell_registrations(peers, seq).await;
    }

    /// The second try at the newest card, soon, by the pipe: the first, or its `ack`, may have been lost on
    /// its way. None to a device that the relay does not say is there.
    pub(super) async fn card_again(self, device: String) {
        tokio::time::sleep(CARD_AGAIN).await;
        let Ok(state) = self.inner.store.load() else {
            return;
        };
        let Some((seq, _)) = own_card(&state) else {
            return;
        };
        let told = state.devices.iter().find(|d| d.identity == device);
        let waits = told.is_some_and(|d| d.card_confirmed < seq && !d.ended_by_peer);
        let Ok(peer) = peer::find(&state, &device, state::now()) else {
            return;
        };
        if waits
            && self.may_repeat(&device, What::Card, seq)
            && self.shows(&state, &peer).await
            && let Some(claim) = self.claim(&format!("card {device}"))
        {
            self.tell_card(claim, device, true).await;
        }
    }

    /// One try, and whether it arrived; a card that is due and does not is tried again at the queue's next
    /// look. By the `pipe` first, or by the direct path.
    pub(super) async fn tell_card(self, claim: Claim, device: String, pipe: bool) -> bool {
        let card =
            |state: &State| own_card(state).map(|(seq, card)| (seq, Reply::Card(Box::new(card))));
        let said = self.say_for_ack(&device, What::Card, pipe, card).await;
        let Some(seq) = said else {
            return false;
        };
        let changes = self.inner.changes.lock().await;
        let Ok(mut state) = self.inner.store.load() else {
            return true;
        };
        let mut first = false;
        if let Some(told) = state.devices.iter_mut().find(|d| d.identity == device) {
            first = told.card_told < seq;
            told.card_told = seq;
        }
        if first {
            // Not saved, it is only sent once more.
            let _ = self.inner.store.save(&state);
        }
        drop((changes, claim));
        // A phone's registration waits for the card: now it may go.
        if own_card(&state).is_some_and(|(newest, _)| newest > seq) || first && state.push.is_some()
        {
            self.inner.queue.back.notify_one();
        }
        true
    }

    /// Keeps the card of the paired device `from`: its own, and newer than the one held (§3.3 rules
    /// 1 and 2), and `ack`s it, also one held already.
    pub(crate) async fn take_card(self, from: PublicKey, card: SignedCard, receipt: Receipt) {
        let Ok(card) = verify::card(card, state::now()) else {
            return;
        };
        if card.identity != from {
            return;
        }
        let changes = self.inner.changes.lock().await;
        let Ok(mut state) = self.inner.store.load() else {
            return;
        };
        let from = hex::encode(from);
        let mut devices = state.devices.iter_mut();
        // One that ended the relation may have said it before: it comes too late.
        let Some(device) = devices.find(|d| d.identity == from && !d.ended_by_peer) else {
            return;
        };
        // One held already is `ack`ed too, or its repeats would not end.
        let newer = decoded(&device.card).is_none_or(|held| card.seq > held.unverified().seq);
        if newer {
            let fetched = hex::decode(&device.prekey).ok();
            let fetched = fetched.and_then(|bytes| SignedPrekey::decode(&bytes).ok());
            let created = card.prekey.unverified().created;
            if fetched.is_some_and(|p| created > p.unverified().created) {
                device.prekey.clear();
            }
            device.card = hex::encode(card.signed().encode());
            // A person stays who the user said yes to: a new name could be another's, or that of a device here.
            if device.is_own() {
                device.name = names::shown(&card.name);
            }
            device.platform = card.platform;
            // Nothing wakes it any more: what is held of it would ring the push token it took back.
            if card.wake == 0 {
                device.wake_tokens.clear();
                device.push_registration = None;
                device.woken_from(card.issued, state::now());
            }
            relations::changed(device);
            if self.inner.store.save(&state).is_err() {
                return;
            }
        }
        drop(changes);
        if newer {
            self.inner.options.events.on_event(Event::Destinations);
        }
        // Before the round restarts, which cuts its connections.
        ack(receipt).await;
        if newer {
            // The next round answers with the new card.
            self.inner.changed.send_replace(());
        }
    }
}

pub(super) fn decoded(card: &str) -> Option<SignedCard> {
    SignedCard::decode(&hex::decode(card).ok()?).ok()
}

/// This device's card and its `seq`.
pub(super) fn own_card(state: &State) -> Option<(u64, SignedCard)> {
    let card = decoded(state.card.as_deref()?)?;
    Some((card.unverified().seq, card))
}
