//! Guardian PCs between people (wire.md §3.5 rule 2): the phone tells each person which of its PCs
//! hold for them, the person keeps that list, and both sides find the peers that are no paired device:
//! a listed guardian, and on a PC a person its owner's phone shares. Neither ever enters
//! [`State::devices`], so neither is a destination.

use std::collections::HashSet;

use hf_crypto::verify;
use hf_identity::Guardians;
use hf_proto::common::PublicKey;
use hf_proto::control::{self, Control};
use hf_proto::identity::card::SignedCard;
use hf_proto::limits::GUARDIANS_PER_MESSAGE;

use super::guardian_card;
use crate::api::Core;
use crate::control::Reply;
use crate::error::Error;
use crate::names;
use crate::peer::{self, Peer};
use crate::push::registration::mobile;
use crate::service::queue::Claim;
use crate::state::{self, Device, Secret, State, Store};

/// A list whose cards alone changed waits this long after the one before.
const DAY: u64 = 24 * 3600;

/// A peer that is no paired device, and what may be said to it and by it.
struct Outsider {
    identity: PublicKey,
    card: SignedCard,
    name: String,
    /// The token it issued to this device.
    send: [u8; 16],
    /// The token it tags what it sends with.
    hear: [u8; 16],
    /// A listed guardian; else a person shared with this PC.
    guardian: bool,
    /// The relation: the person who listed it, or the own device that shared them; identity hex.
    of: String,
}

/// The `guardians` message kept in `text`.
fn read(text: &str) -> Option<control::Guardians> {
    match Control::decode(&hex::decode(text).ok()?).ok()? {
        Control::Guardians(message) => Some(message),
        _ => None,
    }
}

fn key(identity: &str) -> Option<PublicKey> {
    hex::decode(identity).ok()?.try_into().ok()
}

/// The list `contact` sent, rebuilt from what is kept of it.
fn held(contact: &Device, from: &PublicKey, now: u64) -> Guardians {
    let mut list = Guardians::default();
    if let Some(message) = read(&contact.guardians) {
        list.accept(now, from, from, &message);
    }
    list
}

/// Keeps `text` on `contact` when it is a later list than the one held.
fn keep(contact: &mut Device, from: &PublicKey, text: Secret, now: u64) -> bool {
    let Some(new) = read(&text) else {
        return false;
    };
    let taken = held(contact, from, now).accept(now, from, from, &new);
    if taken {
        contact.guardians = text;
    }
    taken
}

/// The listed guardians of the people here and, on a PC, the people shared with it.
fn outsiders(state: &State, now: u64) -> Vec<Outsider> {
    let paired: HashSet<&str> = state.devices.iter().map(|d| d.identity.as_str()).collect();
    let mut found = Vec::new();
    let people = state.devices.iter();
    for contact in people.filter(|d| !d.is_own() && !d.ended_by_peer) {
        let tokens = (state::token(&contact.token), key(&contact.identity));
        let (Ok(send), Some(from)) = tokens else {
            continue;
        };
        // Their guardian may not have heard of a rotation yet.
        let hears = contact.heard_tokens(now);
        for (identity, card) in held(contact, &from, now).cards() {
            found.extend(hears.iter().map(|hear| Outsider {
                identity: *identity,
                card: card.clone(),
                name: names::shown(&card.unverified().name),
                send,
                hear: *hear,
                guardian: true,
                of: contact.identity.clone(),
            }));
        }
    }
    found.extend(
        state
            .shared
            .iter()
            .filter(|s| s.active && s.accepted && s.heard_lately(now))
            .filter_map(|shared| {
                let card = SignedCard::decode(&hex::decode(shared.card.as_str()).ok()?).ok()?;
                let verified = verify::card(card.clone(), now).ok()?;
                Some(Outsider {
                    identity: verified.identity,
                    name: names::shown(&verified.name),
                    card,
                    send: state::token(&shared.token_to_peer).ok()?,
                    hear: state::token(&shared.token_from_peer).ok()?,
                    guardian: false,
                    of: shared.from.clone(),
                })
            }),
    );
    found.retain(|o| !paired.contains(hex::encode(o.identity).as_str()));
    found
}

/// The cards of the peers that are no paired device: they may connect (§6.2 rule 2).
pub(crate) fn cards(state: &State) -> Vec<SignedCard> {
    let found = outsiders(state, state::now());
    found.into_iter().map(|o| o.card).collect()
}

/// The card and name of the unpaired peer `identity`, hex.
pub(crate) fn card_of(state: &State, identity: &str) -> Option<(SignedCard, String)> {
    let found = outsiders(state, state::now()).into_iter();
    let mut found = found.filter(|o| hex::encode(o.identity) == identity);
    found.next().map(|o| (o.card, o.name))
}

/// The peer `identity`, hex, to answer: a paired device, or one of [`outsiders`], that of the relation
/// `of` when it is in more than one.
///
/// # Errors
/// As [`peer::find`].
pub(crate) fn find(
    state: &State,
    identity: &str,
    of: Option<&str>,
    now: u64,
) -> Result<Peer, Error> {
    peer::find(state, identity, now).or_else(|not_paired| {
        let mut found = outsiders(state, now);
        found.retain(|o| hex::encode(o.identity) == identity);
        // The meant one first.
        found.sort_by_key(|o| Some(o.of.as_str()) != of);
        match found.first() {
            Some(o) => Peer::of_card(&o.card, o.send, now),
            None => Err(not_paired),
        }
    })
}

/// The tokens the unpaired peer `sender` may tag its controls with, one for each relation.
pub(crate) fn hears(state: &State, sender: &PublicKey) -> Vec<[u8; 16]> {
    let found = outsiders(state, state::now()).into_iter();
    let theirs = found.filter(|o| o.identity == *sender);
    theirs.map(|o| o.hear).collect()
}

/// Whether the unpaired peer `sender`, by the relation of `token`, may send this: a guardian the
/// `decline` of a hold or the `ack` that says it is kept, a shared person the `ack` or `cancel` of one.
pub(crate) fn may_say(
    state: &State,
    sender: &PublicKey,
    token: &[u8; 16],
    control: &Control,
) -> bool {
    let found = outsiders(state, state::now());
    found
        .iter()
        .filter(|o| o.identity == *sender && o.hear == *token)
        .any(|o| match control {
            Control::Decline(_) | Control::WakeTokens(_) => o.guardian,
            Control::Ack(_) => true,
            Control::Cancel(_) => !o.guardian,
            _ => false,
        })
}

/// The tokens of the shared people, who may withdraw what this PC holds for them.
pub(crate) fn cancel_tokens(state: &State) -> Vec<(PublicKey, [u8; 16])> {
    let found = outsiders(state, state::now()).into_iter();
    let shared = found.filter(|o| !o.guardian);
    shared.map(|o| (o.identity, o.hear)).collect()
}

/// The listed guardians of the person `of`, hex: identity and card.
pub(crate) fn listed(state: &State, of: &str) -> Vec<(String, SignedCard)> {
    let contact = state.devices.iter().find(|d| d.identity == of);
    let contact = contact.filter(|d| !d.is_own() && !d.ended_by_peer);
    let Some((contact, from)) = contact.zip(key(of)) else {
        return Vec::new();
    };
    let list = held(contact, &from, state::now());
    let cards = list.cards();
    cards
        .map(|(id, card)| (hex::encode(id), card.clone()))
        .collect()
}

/// What the guardian `guardian` of the person `of` is called, both identities hex.
pub(crate) fn name_of_listed(state: &State, guardian: &str, of: &str) -> Option<String> {
    let mut found = listed(state, of).into_iter();
    let (_, card) = found.find(|(id, _)| id == guardian)?;
    Some(names::shown(&card.unverified().name))
}

/// The people who are told which PCs hold for them.
fn told(contact: &Device) -> bool {
    !contact.is_own() && contact.accepted && !contact.ended_by_peer
}

fn identities(message: &control::Guardians) -> Vec<PublicKey> {
    let cards = message.cards.iter();
    cards.map(|c| c.unverified().identity).collect()
}

/// The list to send `contact` now, when one is due.
fn due(state: &State, contact: &Device, now: u64) -> Option<control::Guardians> {
    let before = read(&contact.guardians_sent);
    let listed = before.as_ref().map(identities).unwrap_or_default();
    let cards = state.own_devices().filter(|pc| !mobile(pc.platform));
    let cards = cards.filter(|pc| {
        let synced = pc.synced.get(&contact.relation).copied().unwrap_or(0);
        // One already listed stays while a newer change of the relation reaches it.
        let was = key(&pc.identity).is_some_and(|id| listed.contains(&id));
        synced > 0 && (synced >= contact.sync_counter || was)
    });
    let cards = cards.filter(|pc| guardian_card(pc).is_some());
    let cards = cards.filter_map(|pc| SignedCard::decode(&hex::decode(&pc.card).ok()?).ok());
    let most = usize::try_from(GUARDIANS_PER_MESSAGE).unwrap_or(usize::MAX);
    let issued = before.as_ref().map_or(0, |b| b.issued + 1).max(now);
    let message = Guardians::announce(now, cards.take(most), issued).ok()?;
    let due = match &before {
        None => !message.cards.is_empty(),
        // 0 after a rotation: it goes again as it is (§3.5 rule 6).
        Some(before) => {
            contact.guardians_at == 0
                || before.cards != message.cards
                    && (identities(before) != identities(&message)
                        || now >= contact.guardians_at.saturating_add(DAY))
        }
    };
    due.then_some(message)
}

impl Core {
    /// On a phone, sends each person of `peers`, or all, the list that is due.
    pub(crate) async fn tell_guardians(&self, peers: Option<&HashSet<String>>) {
        if !mobile(self.inner.options.platform as u64) {
            return;
        }
        let Ok(state) = self.inner.store.load() else {
            return;
        };
        let now = state::now();
        let mut sends = self.inner.sends.lock().await;
        for contact in state.devices.iter().filter(|d| told(d)) {
            if peers.is_none_or(|peers| peers.contains(&contact.identity))
                && due(&state, contact, now).is_some()
                && let Some(claim) = self.claim(&format!("guardians {}", contact.identity))
            {
                sends.spawn(self.clone().tell_guardian(claim, contact.identity.clone()));
            }
        }
    }

    /// One try; what does not arrive goes at a later look.
    async fn tell_guardian(self, _claim: Claim, to: String) {
        let mut said = Secret::default();
        let of = |state: &State| {
            let mut people = state.devices.iter();
            let contact = people.find(|d| d.identity == to && told(d))?;
            let message = due(state, contact, state::now())?;
            said = Secret::from(hex::encode(message.encode()));
            Some((message.issued, Reply::Guardians(said.clone())))
        };
        if self.say(&to, of).await.is_none() {
            return;
        }
        let _changes = self.inner.changes.lock().await;
        let Ok(mut state) = self.inner.store.load() else {
            return;
        };
        if let Some(contact) = state.devices.iter_mut().find(|d| d.identity == to) {
            contact.guardians_sent = said;
            contact.guardians_at = state::now();
        }
        // Not saved, it is only sent once more.
        let _ = self.inner.store.save(&state);
    }

    /// Keeps the list of the person `from`: only their paired device can say it.
    pub(crate) async fn take_guardians(self, from: PublicKey, list: Secret) {
        let changes = self.inner.changes.lock().await;
        let Ok(mut state) = self.inner.store.load() else {
            return;
        };
        let before = cards(&state);
        let identity = hex::encode(from);
        let mut people = state.devices.iter_mut();
        let contact = people.find(|d| d.identity == identity && !d.is_own() && !d.ended_by_peer);
        let Some(contact) = contact else { return };
        if !keep(contact, &from, list, state::now()) || self.inner.store.save(&state).is_err() {
            return;
        }
        drop(changes);
        if cards(&state) != before {
            // The next round takes their connections.
            self.inner.changed.send_replace(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(issued: u64) -> Secret {
        let message = control::Guardians {
            issued,
            ..control::Guardians::default()
        };
        Secret::from(hex::encode(message.encode()))
    }

    #[test]
    fn an_older_guardians_list_is_ignored_after_a_restart() {
        let mut contact = Device::default();
        assert!(keep(&mut contact, &[1; 32], list(5), 100));
        // Nothing but what is kept on the contact survives a restart.
        assert!(!keep(&mut contact, &[1; 32], list(4), 100));
        assert!(!keep(&mut contact, &[1; 32], list(5), 100));
        assert!(keep(&mut contact, &[1; 32], list(6), 100));
        assert!(contact.guardians == list(6));
    }

    #[test]
    fn a_guardians_list_kept_from_the_future_gives_way_to_the_next() {
        const NOW: u64 = 1_000 * DAY;
        let mut contact = Device::default();
        assert!(keep(&mut contact, &[1; 32], list(NOW + 3 * DAY), NOW));
        assert!(keep(&mut contact, &[1; 32], list(NOW), NOW));
        assert!(!keep(&mut contact, &[1; 32], list(NOW - 1), NOW));
        assert!(contact.guardians == list(NOW));
    }
}
