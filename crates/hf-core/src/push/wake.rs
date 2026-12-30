//! Waking a sleeping phone to take a send (wire §7.2 type 13, §8.8).
//!
//! A send to a phone that the relay says is not connected goes, in this order: direct if it answers; a
//! phone that can be woken is woken; else a guardian takes it; else it waits. The spool stays until the
//! `ack`, whatever a wake answers.

use std::collections::BTreeMap;

use hf_crypto::kdf;
use hf_delivery::plan::{Arrival, PlanInput, Presence, Route, plan};
use hf_delivery::{SendState, WaitReason};
use hf_proto::common::Id16;
use hf_proto::push::WakeToken;
use hf_proto::relay::WakeRequest;
use hf_transport_relay::{ClientError, RelayConfig, RelaySender};

use self::log::Woken;
use super::notice::notice;
use super::registration::Minted;
use super::ways::{GIVE_UP, first_way};
use crate::api::Core;
use crate::error::Error;
use crate::outgoing::Spool;
use crate::peer::Peer;
use crate::pipe;
use crate::send::Via;
use crate::state::{self, State, Store, StoredWakeToken};

mod log;

/// The least time between two wakes of a phone that answers none, in seconds.
const APART: u64 = 600;
/// How long after a wake the relay takes objects for a phone not connected yet (§8.6 rule 1).
const WINDOW: u64 = 50;
/// The wakes a send gets; then it is a guardian's, or waits for the phone to be seen.
const TRIES: u32 = 3;
/// `wake-notice` key 5: open the app, or fetch now from the pipe.
const OPEN_APP: u64 = 1;
pub(super) const FETCH_PIPE: u64 = 2;

// A phone just rung still gets what the pipe holds for it when the direct path is given up on.
const _: () = assert!(GIVE_UP.as_secs() < WINDOW);

/// What to do with a send to a sleeping phone.
pub(super) enum Wake {
    /// It was woken a moment ago: push by the pipe.
    Push,
    /// It is waited for.
    Wait,
    /// It cannot be woken: no token to use, or [`TRIES`] wakes brought nothing.
    Cannot,
}

impl Core {
    /// What `plan()` knows of this send, when its target is a phone that sleeps.
    pub(crate) async fn sleeping(
        &self,
        state: &State,
        peer: &Peer,
        spool: &Spool,
    ) -> Option<PlanInput> {
        let identity = hex::encode(peer.prekey.identity);
        // A guardian wakes only for its own user's phone, and hands what it holds to no other.
        if spool.is_hold() {
            state.own_device(&identity)?;
            let input = self
                .plan_input(state, &identity, spool.bytes())
                .await
                .ok()?;
            let planned = plan(&input);
            let wakes = planned.blocked.is_none() && planned.route != Route::TwoTaps;
            let asleep = input.presence == Presence::Asleep && input.recipient.wake;
            return (asleep && wakes).then_some(input);
        }
        let input = self.plan_input(state, &identity, spool.bytes()).await;
        let mut input = input.ok()?;
        if self.ask_guardians(state, &identity, &input).await {
            let state = self.inner.store.load().ok()?;
            let again = self.plan_input(&state, &identity, spool.bytes()).await;
            input = again.ok()?;
        }
        let asleep = input.presence == Presence::Asleep && input.recipient.wake;
        (asleep && plan(&input).blocked.is_none()).then_some(input)
    }

    /// The push of a send to a sleeping phone; `rest` is what it waits as when it does not arrive.
    pub(crate) async fn push_asleep(
        &self,
        state: &State,
        peer: &Peer,
        id: Id16,
        spool: &mut Spool,
        input: &PlanInput,
        rest: &mut Option<SendState>,
    ) -> Result<(), Error> {
        let (tapped, fetch) = asks(input);
        let (rang, connected) = Box::pin(first_way(
            self.head_start(state, peer).await,
            self.connect_direct(state, peer),
            self.wake_if(state, peer, id, fetch),
            |wake| matches!(wake, Ok(Wake::Push)),
            || self.shows(state, peer),
        ))
        .await;
        let mut direct = Err(Error::Iroh("the phone did not answer".into()));
        if connected {
            direct = self.push_by(&Via::Direct, state, peer, id, spool).await;
            let unanswered = matches!(direct, Err(Error::Iroh(_) | Error::Relay(_)));
            // Every object went: only the `ack` is missing, and a wake brings nothing.
            if !unanswered || spool.delivered() > spool.len() as u64 {
                return direct;
            }
        }
        let wake = match rang {
            Some(wake) => wake,
            None => self.wake_if(state, peer, id, fetch).await,
        };
        // What failed is of this device, as a full disk: the send stays and is tried again.
        let wake = wake.unwrap_or(Wake::Wait);
        let opens = SendState::Waiting(WaitReason::OpensApp);
        // Only a notice that went out can be waited for.
        let rang = self.wake_log().rang(&hex::encode(id));
        let waiting = match wake {
            _ if tapped && rang => SendState::Waiting(WaitReason::Tap),
            Wake::Push if !tapped => SendState::Sending(0),
            _ if rang => SendState::Sending(0),
            _ => opens.clone(),
        };
        match wake {
            Wake::Push => {
                spool.tell(waiting.clone());
                *rest = Some(waiting);
                self.push_by(&Via::Relay, state, peer, id, spool).await
            }
            Wake::Wait => {
                *rest = Some(waiting);
                direct
            }
            Wake::Cannot if spool.is_hold() => direct,
            Wake::Cannot => {
                // Read again, without its tokens: only a plan that cannot wake names a guardian.
                let mut state = self.inner.store.load()?;
                let identity = hex::encode(peer.prekey.identity);
                for device in state.devices.iter_mut().filter(|d| d.identity == identity) {
                    device.wake_tokens.clear();
                    device.push_registration = None;
                }
                if self.target_off(&state, peer, id, spool).await {
                    return Err(Error::Iroh("held by a guardian".into()));
                }
                *rest = Some(opens);
                direct
            }
        }
    }

    /// [`Core::wake_phone`], when a wake can serve this send: `fetch` is what the notice asks for.
    async fn wake_if(
        &self,
        state: &State,
        peer: &Peer,
        id: Id16,
        fetch: Option<u64>,
    ) -> Result<Wake, Error> {
        match fetch {
            Some(fetch) => {
                let notice = notice(state, peer, id, fetch, &self.said_of(id)?)?;
                self.wake_phone(state, peer, id, fetch, notice).await
            }
            None => Ok(Wake::Cannot),
        }
    }

    /// Wakes `peer` with `notice` for the send `id`, unless [`log::Log::instead`] finds a wake that has to do.
    pub(super) async fn wake_phone(
        &self,
        state: &State,
        peer: &Peer,
        id: Id16,
        fetch: u64,
        notice: Vec<u8>,
    ) -> Result<Wake, Error> {
        let _turn = self.inner.queue.wakes.lock().await;
        let identity = hex::encode(peer.prekey.identity);
        let id_hex = hex::encode(id);
        let tap = fetch == OPEN_APP;
        let now = state::now();
        let mut log = self.wake_log();
        let mine = log.sends.get(&id_hex);
        let (tries, at) = mine.map_or((0, 0), |w| (w.tries, w.at));
        if let Some(last) = log.instead(&identity, &id_hex, tap, now).cloned() {
            let open = last.ok && now < last.at + WINDOW && (!tap || log.rang(&id_hex));
            if last.ok && !tap && at != last.at {
                let (tries, asks) = (tries + 1, None);
                log.sends.insert(
                    id_hex,
                    Woken {
                        tries,
                        asks,
                        ..last
                    },
                );
                self.save_wakes(&mut log)?;
            }
            return Ok(if open { Wake::Push } else { Wake::Wait });
        }
        if tries >= TRIES {
            return Ok(Wake::Cannot);
        }
        let mut woken = Woken {
            peer: identity,
            at: now,
            tries,
            asks: Some(fetch),
            ..Woken::default()
        };
        // Kept before the call: a crash during it does not ring twice.
        log.sends.insert(id_hex.clone(), woken.clone());
        self.save_wakes(&mut log)?;
        let rang = self.ring(state, peer, notice, &mut log.held).await;
        // Nothing left this device: no wake to wait ten minutes after.
        let wake = rang.as_ref().map_or(&Wake::Cannot, |wake| wake);
        match wake {
            Wake::Push => {
                woken.tries += 1;
                woken.ok = true;
                log.sends.insert(id_hex, woken);
            }
            // Nothing rang: no wake to wait ten minutes after.
            Wake::Cannot => {
                log.sends.remove(&id_hex);
            }
            Wake::Wait => {}
        }
        // It rang, whether that is kept or not.
        let _ = self.save_wakes(&mut log);
        rang
    }

    /// Asks the peer's relay to wake it, with its newest token first; never a person's. A token that expired is dropped;
    /// one the relay could not push with is left alone for [`APART`].
    pub(super) async fn ring(
        &self,
        state: &State,
        peer: &Peer,
        notice: Vec<u8>,
        held: &mut BTreeMap<String, u64>,
    ) -> Result<Wake, Error> {
        let identity = hex::encode(peer.prekey.identity);
        let to = pipe::target(state, &peer.prekey.identity, peer.token)?;
        let sender = sender(state, &to.origin)?;
        let now = state::now();
        // Read now: a guardian's token may have just been kept.
        let kept = self.inner.store.load()?;
        let device = kept.trusted_device(&identity);
        let mut tokens = device.map(|d| d.wake_tokens.clone()).unwrap_or_default();
        tokens.retain(|t| t.expires > now);
        // One is minted only when none is held, at most one for a ring.
        let mut minted = false;
        if tokens.is_empty() {
            match self.mint_registered(state, &identity).await {
                Minted::Token(token) => {
                    tokens.push(token);
                    minted = true;
                }
                Minted::Later => return Ok(Wake::Wait),
                Minted::Never => {}
            }
        }
        for stored in &tokens {
            let bytes = hex::decode(&stored.bytes)?;
            let hash = hex::encode(kdf::hash(&bytes));
            if held.get(&hash).is_some_and(|until| now < *until) {
                continue;
            }
            let body = WakeRequest {
                token: WakeToken::decode(&bytes)?,
                notice: Some(notice.clone()),
                ..WakeRequest::default()
            };
            match sender.wake(&to.mailbox, &to.token, body.encode()).await {
                Ok(()) => return Ok(Wake::Push),
                Err(ClientError::Relay {
                    code: hf_proto::Error::Expired,
                    ..
                }) => {
                    self.drop_token(&identity, stored).await?;
                    // Refused as soon as it was made: the next one not before [`APART`].
                    if minted {
                        return Ok(Wake::Wait);
                    }
                }
                Err(ClientError::Relay {
                    code: hf_proto::Error::PushFailed,
                    ..
                }) => {
                    held.insert(hash, now + APART);
                }
                // Rate limited, or no answer: it may have rung.
                Err(_) => return Ok(Wake::Wait),
            }
        }
        Ok(Wake::Cannot)
    }

    async fn drop_token(&self, peer: &str, token: &StoredWakeToken) -> Result<(), Error> {
        self.change_peer(peer, |state, at| {
            state.devices[at].wake_tokens.retain(|t| t != token);
        })
        .await
    }
}

/// Whether the send waits for a tap, and what its notice asks for; `None` when a wake does not serve it.
fn asks(input: &PlanInput) -> (bool, Option<u64>) {
    let planned = plan(input);
    let tapped = planned.arrival == Arrival::WhenTapped;
    let seconds = matches!(planned.route, Route::Live | Route::NseSmall)
        && planned.arrival == Arrival::InSeconds;
    let fetch = if tapped { OPEN_APP } else { FETCH_PIPE };
    (tapped, (seconds || tapped).then_some(fetch))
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
