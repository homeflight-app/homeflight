//! Refill on use (§11.2 rule 5): the wake tokens two paired devices hand each other in `wake-tokens`.

use std::cmp::Reverse;
use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use hf_crypto::random;
use hf_proto::common::{Id16, PublicKey};
use hf_proto::limits::RELATION_WAKE_TOKEN_LIFE;
use tokio::sync::mpsc;

use super::tokens::mint_for;
use crate::api::Core;
use crate::control::Reply;
use crate::error::Error;
use crate::replies::{Answer, Replier};
use crate::state::{self, Device, State, Store, StoredWakeToken};

/// Tokens in one refill.
const HANDED: usize = 2;

/// Tokens kept of each peer.
const KEPT: usize = 4;

/// A peer whose newest token lasts less than this is due a refill.
const LEAST: u64 = 12 * 3600;

/// The shortest time between two refills handed to one peer.
const APART: u64 = 3600;

/// How long after a pairing [`APART`] does not count: the other side may not have saved the pair when
/// the first tokens reached it.
const FRESH: u64 = 10 * 60;

/// When after a pairing the tokens are handed over once more.
pub(super) const AGAIN: u64 = 30;

/// The longest the relay is waited for, for the keys the tokens are sealed to.
const MINT_WAIT: Duration = Duration::from_secs(3);

/// The peers a refill is on its way to, by identity.
#[derive(Default)]
pub(crate) struct Refills(Mutex<HashSet<String>>);

impl Refills {
    pub(crate) fn peers(&self) -> std::sync::MutexGuard<'_, HashSet<String>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Core {
    /// Hands `peer` fresh tokens in the background when it is due them: it holds none that lasts
    /// [`LEAST`] more or, with `acking`, it is sent an `ack`. Nothing on a device with no push token or
    /// with no connections; what fails is tried again at the next occasion.
    pub(crate) fn refill(&self, peer: &PublicKey, acking: bool) {
        self.spawn_refill(hex::encode(peer), acking);
    }

    /// [`Core::refill`] for every trusted device that holds no token that lasts.
    pub(crate) fn refill_all(&self) {
        let state = self.inner.store.load().unwrap_or_default();
        if state.push.is_some() {
            for device in state.trusted_devices() {
                self.refill_again(&device.identity, device.paired);
                self.spawn_refill(device.identity.clone(), false);
            }
        }
    }

    /// Hands a peer paired at `paired`, less than [`AGAIN`] ago, its tokens once more when that has
    /// passed.
    fn refill_again(&self, peer: &str, paired: u64) {
        let now = state::now();
        if paired + AGAIN <= now {
            return;
        }
        let wait = Duration::from_secs((paired + AGAIN - now).min(AGAIN));
        // Weak: a `Core` nobody else holds is not kept open for this.
        let inner = Arc::downgrade(&self.inner);
        let peer = peer.to_owned();
        self.spare(async move {
            tokio::time::sleep(wait).await;
            if let Some(inner) = inner.upgrade() {
                let core = Core { inner };
                core.spawn_refill(peer, true);
                // And its registration, which is due once more as well.
                core.inner.queue.back.notify_one();
            }
        });
    }

    fn spawn_refill(&self, peer: String, acking: bool) {
        if !self.inner.refills.peers().insert(peer.clone()) {
            return;
        }
        let core = self.clone();
        self.spare(async move {
            // A refill that fails says nothing: the next occasion tries again.
            let _ = core.hand_tokens(&peer, acking).await;
            core.inner.refills.peers().remove(&peer);
        });
    }

    async fn hand_tokens(&self, peer: &str, acking: bool) -> Result<(), Error> {
        let state = self.inner.store.load()?;
        let Some(push) = state.push.clone() else {
            return Ok(());
        };
        let device = state.trusted_device(peer);
        let links = self.inner.links.borrow().clone();
        let (Some(device), Some(links)) = (device, links) else {
            return Ok(());
        };
        let Some(direct) = links.iroh() else {
            return Ok(());
        };
        if !due(device.wake_sent, device.paired, state::now(), acking) {
            return Ok(());
        }
        let Ok(to) = PublicKey::try_from(hex::decode(peer)?) else {
            return Ok(());
        };
        let relation = self.relation(peer).await?;
        let Ok(tokens) = tokio::time::timeout(MINT_WAIT, self.mint(peer, relation)).await else {
            return Ok(());
        };
        let tokens = tokens?;
        let expires = tokens.iter().map(|t| t.expires).min().unwrap_or(0);
        let answer = Answer {
            to,
            pipe: false,
            reply: Reply::WakeTokens(tokens),
        };
        // Nobody reads why it could not go.
        let (messages, _) = mpsc::unbounded_channel();
        let replier = Replier::new(state, direct, links.relay(), messages);
        if replier.deliver(answer).await {
            self.change_peer(peer, |state, at| {
                // Tokens of a push token that changed meanwhile count for nothing.
                if state.push.as_ref().is_some_and(|p| p.token == push.token) {
                    state.devices[at].wake_sent = expires;
                }
            })
            .await?;
        }
        Ok(())
    }

    async fn mint(&self, peer: &str, relation: Id16) -> Result<Vec<StoredWakeToken>, Error> {
        let mut tokens = Vec::with_capacity(HANDED);
        for _ in 0..HANDED {
            let token = mint_for(self, peer, relation).await?;
            tokens.push(StoredWakeToken {
                bytes: hex::encode(token.encode()),
                expires: token.expires,
            });
        }
        Ok(tokens)
    }

    /// The relation id of the pair with `peer`.
    async fn relation(&self, peer: &str) -> Result<Id16, Error> {
        // No released version made a pair without one: such a pair gets a random one, kept.
        let fresh = hex::encode(random::bytes::<16>()?);
        let mut relation = String::new();
        self.change_peer(peer, |state, at| {
            let held = &mut state.devices[at].relation;
            if held.is_empty() {
                held.clone_from(&fresh);
            }
            relation.clone_from(held);
        })
        .await?;
        let id = hex::decode(relation)?.try_into();
        id.map_err(|_| Error::Usage("that device is not paired".into()))
    }

    /// Keeps the tokens `from` gave to wake it; nothing from a person not accepted, or a device
    /// that is not paired (any more).
    pub(crate) async fn take_wake_tokens(self, from: PublicKey, tokens: Vec<StoredWakeToken>) {
        let now = state::now();
        let from = hex::encode(from);
        let kept = self.change_peer(&from, |state, at| {
            take(&mut state.devices[at], tokens, now);
        });
        // What cannot be saved now comes again with the next refill.
        let _ = kept.await;
    }

    /// Saves what `change` does to the trusted device `peer`, if it is one and anything changed.
    pub(super) async fn change_peer(
        &self,
        peer: &str,
        change: impl FnOnce(&mut State, usize),
    ) -> Result<(), Error> {
        let _changes = self.inner.changes.lock().await;
        let mut state = self.inner.store.load()?;
        let trusted = state.trusted_device(peer).is_some();
        let mut devices = state.devices.iter();
        let Some(at) = devices.position(|d| d.identity == peer).filter(|_| trusted) else {
            return Ok(());
        };
        let before = snapshot(&state, at);
        change(&mut state, at);
        if snapshot(&state, at) != before {
            self.inner.store.save(&state)?;
        }
        Ok(())
    }
}

/// What a refill may change of the device `at`.
fn snapshot(state: &State, at: usize) -> (String, Vec<StoredWakeToken>, u64, u8) {
    let device = &state.devices[at];
    let tokens = device.wake_tokens.clone();
    let rings = device.rotate_rings;
    (device.relation.clone(), tokens, device.wake_sent, rings)
}

/// Whether a peer whose last tokens expire at `sent`, 0 for none, gets new ones at `now`; it was
/// paired at `paired`.
fn due(sent: u64, paired: u64, now: u64, acking: bool) -> bool {
    // They were minted, and handed over, a token's life before they expire.
    let apart = now.saturating_add(RELATION_WAKE_TOKEN_LIFE) >= sent.saturating_add(APART);
    (apart || now < paired + FRESH) && (acking || sent < now + LEAST)
}

/// Keeps the tokens `device` gave, but those of a push token it took back since: a relay or a guardian may say
/// an old `wake-tokens` again for days.
fn take(device: &mut Device, mut tokens: Vec<StoredWakeToken>, now: u64) {
    let from = device.wake_from.saturating_add(RELATION_WAKE_TOKEN_LIFE);
    tokens.retain(|t| t.expires >= from);
    keep(&mut device.wake_tokens, tokens, now);
}

/// Adds `new` to `held` and keeps the [`KEPT`] newest that have not expired.
pub(super) fn keep(held: &mut Vec<StoredWakeToken>, new: Vec<StoredWakeToken>, now: u64) {
    for token in new {
        if !held.iter().any(|h| h.bytes == token.bytes) {
            held.push(token);
        }
    }
    held.retain(|t| t.expires > now);
    held.sort_by_key(|t| Reverse(t.expires));
    held.truncate(KEPT);
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 10_000_000;

    fn minted(at: u64) -> StoredWakeToken {
        StoredWakeToken {
            bytes: at.to_string(),
            expires: at + RELATION_WAKE_TOKEN_LIFE,
        }
    }

    #[test]
    fn wake_tokens_said_again_do_not_displace_newer_ones() {
        let mut device = Device::default();
        let monday = vec![minted(NOW - 200), minted(NOW - 201)];
        take(&mut device, monday.clone(), NOW);
        take(&mut device, vec![minted(NOW - 1), minted(NOW)], NOW);
        take(&mut device, monday, NOW);
        assert!(device.wake_tokens[0] == minted(NOW));
        assert!(device.wake_tokens[1] == minted(NOW - 1));
    }

    #[test]
    fn those_of_a_push_token_taken_back_are_not_taken_again() {
        let mut device = Device {
            wake_from: NOW - 100,
            ..Device::default()
        };
        take(&mut device, vec![minted(NOW - 101)], NOW);
        assert!(device.wake_tokens.is_empty());
        take(&mut device, vec![minted(NOW - 100)], NOW);
        assert_eq!(device.wake_tokens.len(), 1);
    }

    #[test]
    fn a_push_token_taken_back_with_the_clock_ahead_does_not_refuse_the_next_wake_tokens() {
        let mut device = Device::default();
        device.woken_from(NOW + 30 * 24 * 3600, NOW);
        take(&mut device, vec![minted(NOW - 1)], NOW);
        assert!(device.wake_tokens.is_empty());
        take(&mut device, vec![minted(NOW)], NOW);
        assert_eq!(device.wake_tokens.len(), 1);
    }
}
