//! Applies a completed pairing to the state.

use hf_pairing::{Outcome, Relation};

use super::{Core, Event};
use crate::api::ending::keep_replaced;
use crate::error::Error;
use crate::names;
use crate::relations;
use crate::service::pending;
use crate::state::{self, Device, PairKind, Store};

/// What this side chose, to keep with the pair.
pub(super) struct Stored {
    /// What this side gives the person it invited; `None` when it did not invite one.
    pub grant: Option<state::Grant>,
    /// What this side calls the person it invited; empty otherwise.
    pub label: String,
    /// It ran on a listed invitation, which leaves the list in the same save.
    pub invitation: bool,
    /// The token this side gave.
    pub issued: [u8; 16],
    /// The `seq` of the card it gave; a newer one made meanwhile is told later.
    pub card_told: u64,
}

impl Core {
    /// Applies the outcome to `devices`, and saves; nothing for a pairing cancelled meanwhile. Both users
    /// said yes, so it takes the place of the pair with the same device, but nothing turns one kind into
    /// the other while it lasts.
    pub(super) async fn store_pair(
        &self,
        id: &str,
        outcome: &Outcome,
        stored: Stored,
    ) -> Result<String, Error> {
        let device = device_from(outcome, &stored);
        let name = device.name.clone();
        let _changes = self.inner.changes.lock().await;
        let mut state = self.inner.store.load()?;
        // Held until the save: a cancel takes the pairing off this list first, or comes too late.
        let pairings = self.pairings();
        let listed = !stored.invitation || state.invitations.iter().any(|i| i.id == id);
        if !pairings.contains_key(id) || !listed {
            return Err(Error::Usage("the pairing was cancelled".into()));
        }
        state.invitations.retain(|i| i.id != id);
        state.half.retain(|d| d.identity != device.identity);
        let mut held = state.devices.iter();
        let other = |d: &Device| d.identity == device.identity && d.is_own() != device.is_own();
        if let Some(at) = held.position(other) {
            if !state.devices[at].ended_by_peer {
                return Err(Error::Already);
            }
            // Of the other kind, and over: nothing of it goes on.
            let before = state.devices.remove(at);
            if !before.is_own() {
                keep_replaced(&mut state, &before);
            }
        }
        let mut held = state.devices.iter_mut();
        if let Some(existing) = held.find(|d| d.identity == device.identity) {
            // The other side may not have kept it: the one there is goes on until it shows it did.
            let (over, identity) = (existing.ended_by_peer, device.identity.clone());
            existing.next = Some(Box::new(device));
            if over {
                pending::promote(&mut state, &identity);
            }
        } else {
            pending::add(&mut state, device);
        }
        self.inner.store.save(&state)?;
        drop(pairings);
        self.inner.changed.send_replace(());
        self.inner.queue.back.notify_one();
        self.inner.options.events.on_event(Event::Destinations);
        Ok(name)
    }

    /// Keeps apart the pair this side said yes to and the other never answered: its yes may be what was lost,
    /// and then it uses the pair. Nothing shows it, and nothing but a sign of that is taken by it.
    pub(super) async fn keep_half(&self, outcome: &Outcome, stored: &Stored) {
        let device = device_from(outcome, stored);
        let _changes = self.inner.changes.lock().await;
        let Ok(mut state) = self.inner.store.load() else {
            return;
        };
        state.half.retain(|d| d.identity != device.identity);
        let mut held = state.devices.iter_mut();
        match held.find(|d| d.identity == device.identity) {
            Some(existing) if existing.is_own() != device.is_own() => return,
            Some(existing) => existing.next = Some(Box::new(device)),
            None => state.half.push(device),
        }
        if self.inner.store.save(&state).is_ok() {
            self.inner.changed.send_replace(());
            self.inner.queue.back.notify_one();
        }
    }
}

/// The destination a completed pairing gives.
fn device_from(outcome: &Outcome, stored: &Stored) -> Device {
    let Outcome::Paired { peer, relation, .. } = outcome;
    let mut device = Device {
        // Whoever this side invited needs no question (§3.5).
        accepted: stored.grant.is_some(),
        identity: hex::encode(peer.card.identity),
        kind: match relation {
            Relation::Own => PairKind::Own,
            Relation::Person => PairKind::Person,
        },
        grant: stored.grant.clone(),
        name: names::shown(&peer.card.name),
        label: stored.label.clone(),
        platform: peer.card.platform,
        card: hex::encode(peer.card.signed().encode()),
        token: hex::encode(peer.send_token),
        issued: hex::encode(stored.issued),
        prekey: String::new(),
        card_told: stored.card_told,
        card_confirmed: stored.card_told,
        paired: state::now(),
        relation: hex::encode(peer.relation),
        ..Device::default()
    };
    relations::changed(&mut device);
    device
}
