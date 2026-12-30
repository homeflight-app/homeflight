//! Watches (wire §8.7): a phone whose send waits for a device that is off asks that device's relay to
//! wake it when the device comes back. A desktop posts none: it retries by itself.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use hf_crypto::envelope::{Seal, TagKey, seal_control};
use hf_delivery::{SendState, WaitReason};
use hf_proto::common::Ext;
use hf_proto::control::WakeNotice;
use hf_proto::identity::card::SignedCard;
use hf_proto::limits::PREKEY_AGE_MAX;
use hf_proto::push::WakeToken;
use hf_proto::relay::WatchRequest;
use hf_transport_relay::{ClientError, RelayConfig, RelaySender};
use tokio::time::Instant;

use super::tokens::mint_self;
use crate::api::{Core, Direction, device_of};
use crate::error::Error;
use crate::history::Record;
use crate::peer::Peer;
use crate::pipe;
use crate::service::queue::tid;
use crate::state::{self, State, Store, StoredWakeToken};

/// Sends that start waiting this close together are one post.
const COALESCE: Duration = Duration::from_secs(1);
/// How often a watch is posted again: a relay keeps them in memory (§8.7 rule 5).
const AGAIN: u64 = 6 * 3600;
/// After a new connection to the relay they are posted again within this time, each device at a moment of its
/// own: a relay that restarted lost them all, and all its devices come back together.
const SPREAD: Duration = Duration::from_secs(30);
/// The first and the longest wait after a post that failed; it doubles.
const RETRY_MIN: u64 = 60;
const RETRY_MAX: u64 = 3600;
/// The wait a relay that says "too many" and no more gets.
const LIMITED: u64 = 600;
const DAY: u64 = 24 * 3600;
/// The longest a watch and its token last (§11.2 rule 4).
const LIFE: u64 = 7 * DAY;
/// `wake-notice` key 5: open the app.
pub(super) const OPEN_APP: u64 = 1;

/// What was done about one peer's watch; kept while the service runs, so that each start posts again.
struct Slot {
    /// The send it named and its deadline.
    posted: Option<(String, u64)>,
    /// When to post again, or to try again.
    again: Instant,
    /// The wait after the last post, when it failed; 0 when it did not.
    failed: u64,
    /// The relay said "too many": nothing brings the next post forward.
    limited: bool,
}

/// Brings the next post of every watch forward to a moment within [`SPREAD`] from `now`.
fn sooner(slots: &mut HashMap<String, Slot>, now: Instant) {
    let mut part = [0u8; 2];
    // Without randomness: at once.
    _ = getrandom::fill(&mut part);
    let at = now + SPREAD * u32::from(u16::from_be_bytes(part)) / u32::from(u16::MAX);
    for slot in slots.values_mut().filter(|s| !s.limited) {
        slot.again = slot.again.min(at);
    }
}

/// The send to each peer that a watch names, with its deadline: of those that wait, the one with the
/// latest. The one posted stays one of them while it is being tried, as those of `still` are.
fn wanted<'a>(
    records: &'a [Record],
    slots: &HashMap<String, Slot>,
    still: &HashSet<String>,
    now: u64,
) -> HashMap<&'a str, (&'a Record, u64)> {
    let mut all: HashMap<&str, (&Record, u64)> = HashMap::new();
    for record in records {
        let peer = device_of(&record.peer);
        let named = slots.get(peer).and_then(|s| s.posted.as_ref());
        let waits = match record.state {
            SendState::Waiting(WaitReason::DeviceOn | WaitReason::OpensApp)
                if !still.contains(&record.id) =>
            {
                true
            }
            SendState::Waiting(WaitReason::DeviceOn)
            | SendState::Sending(_)
            | SendState::Retrying => named.is_some_and(|(id, _)| *id == record.id),
            _ => false,
        };
        let deadline = record.outbox.as_ref().map_or(0, |o| o.expires);
        let later = all.get(peer).is_none_or(|(_, latest)| deadline > *latest);
        if record.direction == Direction::Sent && waits && deadline > now && later {
            all.insert(peer, (record, deadline));
        }
    }
    all
}

/// The wait the relay asks for when it says "too many"; bounded, as it may be a stranger's.
fn too_many(error: &Error) -> Option<u64> {
    match error {
        Error::Relay(ClientError::Relay {
            code: hf_proto::Error::RateLimited,
            retry_after,
            ..
        }) => Some(retry_after.unwrap_or(LIMITED).clamp(1, AGAIN)),
        _ => None,
    }
}

/// The wait in seconds after a post that failed with `error`; `failed` is the one before it, or 0.
fn next_wait(failed: u64, error: &Error) -> u64 {
    let doubled = failed.saturating_mul(2).clamp(RETRY_MIN, RETRY_MAX);
    too_many(error).unwrap_or(doubled)
}

/// Whether the token that ends at `expires` may be used at `now` for a send that ends at `deadline`:
/// it has not ended and is not more than a day short.
fn usable(expires: u64, deadline: u64, now: u64) -> bool {
    expires > now && expires.saturating_add(DAY) >= deadline
}

impl Core {
    /// Posts and renews the watches, for as long as the service runs.
    pub(crate) async fn keep_watching(self) {
        let mut slots = HashMap::new();
        loop {
            let next = self.post_watches(&mut slots).await;
            tokio::select! {
                () = self.inner.watching.notified() => tokio::time::sleep(COALESCE).await,
                () = self.inner.relay_back.notified() => sooner(&mut slots, Instant::now()),
                () = tokio::time::sleep_until(next) => {}
            }
        }
    }

    /// Posts the watches that are due; returns when to look again with no news.
    async fn post_watches(&self, slots: &mut HashMap<String, Slot>) -> Instant {
        let mut next = Instant::now() + Duration::from_secs(AGAIN);
        let Ok(state) = self.watcher().await else {
            return next;
        };
        let now = state::now();
        let records = self.history().list(now);
        let still = self.inner.queue.still().clone();
        for (peer, (send, deadline)) in wanted(&records, slots, &still, now) {
            let Some(device) = state.trusted_device(peer) else {
                continue;
            };
            let slot = slots.entry(peer.to_owned()).or_insert_with(|| Slot {
                posted: None,
                again: Instant::now(),
                failed: 0,
                limited: false,
            });
            let named = Some((send.id.clone(), deadline));
            let same = slot.posted == named && device.watch_token.is_some();
            if Instant::now() < slot.again && (same || slot.failed > 0) {
                next = next.min(slot.again);
                continue;
            }
            let wait = match self.post_watch(&state, peer, send, deadline).await {
                Ok(expires) => {
                    slot.posted = named;
                    slot.failed = 0;
                    slot.limited = false;
                    // A relay may keep it for less than asked: post again before it ends.
                    let left = expires.saturating_sub(state::now());
                    left.saturating_sub(RETRY_MIN).clamp(RETRY_MIN, AGAIN)
                }
                Err(error) => {
                    slot.failed = next_wait(slot.failed, &error);
                    slot.limited = too_many(&error).is_some();
                    slot.failed
                }
            };
            slot.again = Instant::now() + Duration::from_secs(wait);
            next = next.min(slot.again);
        }
        next
    }

    /// The state of a phone that posts watches, with its self token made.
    pub(super) async fn watcher(&self) -> Result<State, Error> {
        let _changes = self.inner.changes.lock().await;
        let mut state = self.inner.store.load()?;
        if state.push.is_none() || state.relay.is_none() {
            return Err(Error::Usage("this device posts no watch".into()));
        }
        // Made once and never replaced: it is nobody else's (§4.2).
        if state.self_token.is_empty() {
            let mut token = [0; 16];
            getrandom::fill(&mut token).map_err(|e| Error::Io(std::io::Error::other(e)))?;
            state.self_token = hex::encode(token).into();
            self.inner.store.save(&state)?;
        }
        Ok(state)
    }

    /// The token of the watch on `peer`, for a send that ends at `deadline`. The one kept is used until
    /// it ends more than a day before that, so that posting again replaces the watch; an older watch may
    /// then live beside the new one until it ends.
    async fn watch_token(
        &self,
        state: &State,
        peer: &str,
        deadline: u64,
    ) -> Result<StoredWakeToken, Error> {
        let now = state::now();
        let device = state.devices.iter().find(|d| d.identity == peer);
        let held = device.and_then(|d| d.watch_token.clone());
        if let Some(held) = held
            && usable(held.expires, deadline, now)
        {
            return Ok(held);
        }
        let token = mint_self(self, now + LIFE).await?;
        let stored = StoredWakeToken {
            expires: token.expires,
            bytes: hex::encode(token.encode()),
        };
        let _changes = self.inner.changes.lock().await;
        let mut state = self.inner.store.load()?;
        if let Some(device) = state.devices.iter_mut().find(|d| d.identity == peer) {
            device.watch_token = Some(stored.clone());
            self.inner.store.save(&state)?;
        }
        Ok(stored)
    }

    /// Posts the watch on `peer` to its relay; returns when the relay says it ends.
    async fn post_watch(
        &self,
        state: &State,
        peer: &str,
        send: &Record,
        deadline: u64,
    ) -> Result<u64, Error> {
        let token = self.watch_token(state, peer, deadline).await?;
        let now = state::now();
        let expires = deadline.min(token.expires);
        let target = crate::peer::find(state, peer, now)?;
        let to = pipe::target(state, &target.prekey.identity, target.token)?;
        let body = WatchRequest {
            expires,
            token: Some(WakeToken::decode(&hex::decode(&token.bytes)?)?),
            notice: Some(notice(state, send, expires, now)?),
            ..WatchRequest::default()
        };
        let sender = sender(state, &to.origin)?;
        Ok(sender.watch(&to.mailbox, &to.token, body.encode()).await?)
    }
}

/// The notice of the watch of `send`.
fn notice(state: &State, send: &Record, expires: u64, now: u64) -> Result<Vec<u8>, Error> {
    let notice = WakeNotice {
        transfer: tid(&send.id)?,
        files: send.names.len() as u64,
        bytes: send.bytes,
        fetch: OPEN_APP,
        media_type: None,
        sender: None,
        ext: Ext::default(),
    };
    seal_own_notice(state, &notice, expires, now)
}

/// The kind-2 head with `notice` that this device seals to itself (§4.2).
pub(super) fn seal_own_notice(
    state: &State,
    notice: &WakeNotice,
    expires: u64,
    now: u64,
) -> Result<Vec<u8>, Error> {
    let none = || Error::Usage("this device has no card".into());
    let card = state.card.as_deref().ok_or_else(none)?;
    let card = SignedCard::decode(&hex::decode(card)?)?;
    let token = state::token(&state.self_token)?;
    let own = Peer::of_card(&card, token, now)?;
    let key = state::identity_key(state)?;
    let seal = Seal {
        key: &key,
        to: &own.prekey,
        tag_key: TagKey::Token(token),
        created: now,
        expires: expires.min(own.prekey.created + PREKEY_AGE_MAX),
    };
    Ok(seal_control(&seal, notice.encode())?.head)
}

/// A sender to the relay at `origin`, with the pinned certificate when it is this device's own.
pub(super) fn sender(state: &State, origin: &str) -> Result<RelaySender, Error> {
    let own = state.relay.as_ref();
    let mut config = RelayConfig::new(origin.to_owned(), origin.to_owned());
    config.dev = own.is_some_and(|r| r.dev);
    let pin = own.filter(|r| r.url == origin);
    let pin = pin.and_then(|r| r.pin_cert.as_deref());
    config.pinned_cert = pin.map(hex::decode).transpose()?;
    Ok(RelaySender::new(config)?)
}

#[cfg(test)]
mod tests;
