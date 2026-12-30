//! Answering the relay's queries (wire §8.9): a paired device asks for this device's newest signed
//! prekey, or a phone's own device or accepted person for a token to wake it with; on a PC, a person
//! the phone shared asks for either about the phone. An own device also asks whether this one knows
//! another own device.

use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

use hf_crypto::prekey_box;
use hf_proto::common::PublicKey;
use hf_proto::identity::card::SignedCard;
use hf_proto::relay::{PipeOffer, QueryKind, RelayQuery};
use hf_transport_relay::{RelayClient, token_hash};
use tokio::sync::mpsc::UnboundedSender;

use super::registration::usable;
use super::tokens::mint_for;
use crate::api::Core;
use crate::control::{self, Reply};
use crate::guardian::person_holds::Offer;
use crate::peer;
use crate::state::{self, Device, SharedRelation, State, Store, StoredWakeToken};

mod guardian;
mod limits;

pub(crate) use limits::Limits;
use limits::Turn;

/// The longest a token is minted for: the relay waits 10 s for the whole answer.
const MINT_WAIT: Duration = Duration::from_secs(8);

/// Whom a query is for, once it may be answered.
enum Allowed<'a> {
    /// This device, asked about itself by `asker`.
    Myself { asker: &'a Device },
    /// This device's owner's `phone`, asked about by the person of `shared`.
    Guardian {
        shared: &'a SharedRelation,
        phone: &'a Device,
    },
    /// This device, asked by the own device with the token `token` whether it knows `about`, another.
    Knows { token: [u8; 16], about: &'a Device },
}

impl Allowed<'_> {
    /// Tells one asker from another.
    fn who(&self) -> String {
        match self {
            Allowed::Myself { asker } => asker.identity.clone(),
            Allowed::Guardian { shared, phone } => {
                format!("{} {}", phone.identity, hex::encode(shared.relation))
            }
            Allowed::Knows { about, .. } => about.identity.clone(),
        }
    }
}

/// The token of `device` the query was made with.
fn asked_with(device: &Device, query: &RelayQuery) -> Option<[u8; 16]> {
    let mut tokens = device.registered_tokens().into_iter();
    tokens.find(|token| token_hash(token) == query.token_hash)
}

/// Who may ask, and for whom: the only place that decides it. `open` is whether the wait after a
/// start is over, which only what is said about another device needs.
fn may_answer<'a>(query: &RelayQuery, state: &'a State, open: bool) -> Option<Allowed<'a>> {
    if query.device != state::device_id_of(state).ok()? {
        if let Some((token, about)) = guardian::known(query, state) {
            return Some(Allowed::Knows { token, about });
        }
        let (shared, phone) = guardian::allowed(query, state, open)?;
        return Some(Allowed::Guardian { shared, phone });
    }
    let asker = state
        .devices
        .iter()
        .find(|d| asked_with(d, query).is_some())?;
    let may = match query.kind {
        QueryKind::Card => true,
        // Only a phone has a push token; one not accepted, or ended, may not wake it.
        QueryKind::WakeToken => {
            state.push.is_some() && state.trusted_device(&asker.identity).is_some()
        }
    };
    may.then_some(Allowed::Myself { asker })
}

/// How often, and how long apart, a chunk waits for its hold.
const NOT_YET: u32 = 20;
const HOLD_WAIT: Duration = Duration::from_millis(100);

/// What answers the queries of one connection.
#[derive(Clone)]
pub(crate) struct Answers {
    /// The state the connection was opened with: what a connection with no `Core` answers cards from.
    kept: Arc<State>,
    core: Option<Weak<crate::api::Inner>>,
    limits: Arc<Mutex<Limits>>,
}

impl Answers {
    pub(crate) fn new(state: &State, core: Option<&Core>) -> Self {
        Answers {
            kept: Arc::new(state.clone()),
            core: core.map(|c| Arc::downgrade(&c.inner)),
            limits: core.map_or_else(Arc::default, |c| Arc::clone(&c.inner.answers)),
        }
    }

    /// Answers `query` in its own task: minting fetches over the network, and offers must not wait.
    pub(crate) fn spawn(&self, client: Weak<RelayClient>, query: RelayQuery) {
        let answers = self.clone();
        let core = self.core.as_ref().and_then(Weak::upgrade);
        let core = core.map(|inner| Core { inner });
        let owner = core.clone();
        let task = async move {
            match (query.kind, core) {
                (QueryKind::Card, core) => answers.card(core.as_ref(), &client, &query),
                (QueryKind::WakeToken, Some(core)) => answers.wake(&core, &client, &query).await,
                (QueryKind::WakeToken, None) => reply(&client, &query, None),
            }
        };
        // With no core there is nothing to save.
        match owner {
            Some(core) => core.spare(task),
            None => drop(tokio::spawn(task)),
        }
    }

    /// The relay took this device: its watches are posted again, and its service follows the iroh relay
    /// announced meanwhile. In its own task: another change of the state may be waiting for the network.
    pub(crate) fn connected(&self, client: &Weak<RelayClient>) {
        let core = self.core.as_ref().and_then(Weak::upgrade);
        let (Some(inner), Some(client)) = (core, client.upgrade()) else {
            return;
        };
        inner.relay_back.notify_one();
        let (kept, iroh) = (Arc::clone(&self.kept), client.iroh_relay());
        // A state that cannot be read or saved now is tried at the next connection.
        let core = Core { inner };
        core.clone().spare(async move {
            let _ = core.follow(kept.relay.as_ref(), iroh).await;
        });
    }

    /// Hands `offer` to `offers`, unless it is a person's and not to be fetched.
    pub(crate) fn offer(&self, offer: PipeOffer, offers: &UnboundedSender<PipeOffer>) {
        let core = self.core.as_ref().and_then(Weak::upgrade);
        let core = core.filter(|inner| inner.sharing.is_shared(&offer.token_hash));
        let Some(core) = core.map(|inner| Core { inner }) else {
            drop(offers.send(offer));
            return;
        };
        let offers = offers.clone();
        // In its own task: the hold of a chunk may still be being written.
        tokio::spawn(async move {
            for _ in 0..NOT_YET {
                match core.judge_offer(&offer) {
                    Offer::Fetch => return drop(offers.send(offer)),
                    Offer::Leave => return,
                    Offer::NotYet => tokio::time::sleep(HOLD_WAIT).await,
                }
            }
        });
    }

    fn turn(&self, query: &RelayQuery, push: &str) -> Turn {
        let mut limits = self.limits.lock().unwrap_or_else(PoisonError::into_inner);
        limits.turn((query.token_hash, query.kind), push, state::now())
    }

    fn card(&self, core: Option<&Core>, client: &Weak<RelayClient>, query: &RelayQuery) {
        let loaded = core.and_then(|c| c.inner.store.load().ok());
        // A load that fails answers nothing: the copy may name a device since removed.
        let state = match core {
            Some(_) => loaded.as_ref(),
            None => Some(&*self.kept),
        };
        let open = core.is_some_and(|c| c.inner.sharing.is_open());
        let head = state.and_then(|state| {
            let allowed = may_answer(query, state, open)?;
            // Which of several it knows may be asked at once.
            let own = matches!(allowed, Allowed::Knows { .. });
            if !own && matches!(self.turn(query, ""), Turn::Refused) {
                return None;
            }
            match allowed {
                Allowed::Myself { asker } => {
                    let card = hex::decode(state.card.as_deref()?).ok()?;
                    let card = SignedCard::decode(&card).ok()?;
                    let token = asked_with(asker, query)?;
                    prekey_box::seal(&token, &query.device, &card.unverified().prekey).ok()
                }
                Allowed::Guardian { shared, phone } => {
                    let token = state::token(&shared.token_from_peer).ok()?;
                    guardian::card(query, &token, phone)
                }
                Allowed::Knows { token, about } => guardian::card(query, &token, about),
            }
        });
        reply(client, query, head);
    }

    async fn wake(&self, core: &Core, client: &Weak<RelayClient>, query: &RelayQuery) {
        let Some((asker, token)) = self.wake_token(core, query).await else {
            return reply(client, query, None);
        };
        // Looked at again, with no change possible until the answer left: the relation may have ended
        // while the token was minted.
        let _changes = core.inner.changes.lock().await;
        let open = core.inner.sharing.is_open();
        let head = core.inner.store.load().ok().and_then(|state| {
            let still = may_answer(query, &state, open)?;
            if still.who() != asker {
                return None;
            }
            match still {
                Allowed::Myself { asker } => sealed(&state, &asker.identity, token),
                Allowed::Guardian { shared, .. } => guardian::sealed(&state, shared, token),
                Allowed::Knows { .. } => None,
            }
        });
        reply(client, query, head);
    }

    /// Who asked, as [`Allowed::who`] tells, and the token they get.
    async fn wake_token(
        &self,
        core: &Core,
        query: &RelayQuery,
    ) -> Option<(String, StoredWakeToken)> {
        let state = core.inner.store.load().ok()?;
        let allowed = may_answer(query, &state, core.inner.sharing.is_open())?;
        let push = match &allowed {
            Allowed::Myself { .. } => state.push.as_ref()?.token.clone(),
            Allowed::Guardian { phone, .. } => usable(phone, state::now())?.push.token.clone(),
            Allowed::Knows { .. } => return None,
        };
        let token = match self.turn(query, &push) {
            Turn::Refused => return None,
            Turn::Again(token) => token,
            Turn::Mint => {
                let mint = mint(core, &state, &allowed);
                let token = tokio::time::timeout(MINT_WAIT, mint).await.ok()??;
                let mut limits = self.limits.lock().unwrap_or_else(PoisonError::into_inner);
                let key = (query.token_hash, query.kind);
                limits.keep(key, push, token.clone(), state::now());
                token
            }
        };
        Some((allowed.who(), token))
    }
}

/// A new token for what `allowed` asks about.
async fn mint(core: &Core, state: &State, allowed: &Allowed<'_>) -> Option<StoredWakeToken> {
    match allowed {
        Allowed::Myself { asker } => {
            let relation = hex::decode(&asker.relation).ok()?.try_into().ok()?;
            let token = mint_for(core, &asker.identity, relation).await.ok()?;
            Some(StoredWakeToken {
                bytes: hex::encode(token.encode()),
                expires: token.expires,
            })
        }
        Allowed::Guardian { shared, phone } => guardian::mint(core, state, shared, phone).await,
        Allowed::Knows { .. } => None,
    }
}

fn reply(client: &Weak<RelayClient>, query: &RelayQuery, head: Option<Vec<u8>>) {
    if let Some(client) = client.upgrade() {
        client.query_reply(query.id, head);
    }
}

/// The `wake-tokens` head for `asker`, sealed to the prekey of its stored card; `None` when that is too
/// old to seal to.
fn sealed(state: &State, asker: &str, token: StoredWakeToken) -> Option<Vec<u8>> {
    let now = state::now();
    let peer = peer::find(state, asker, now).ok()?;
    let answer = Reply::WakeTokens(vec![token]);
    control::seal(state, &peer, &answer, now)
        .ok()
        .map(|sealed| sealed.1)
}

/// The tokens in the head a wake-token query got, when it opens and the device asked, `asked`, signed it.
#[must_use]
pub fn open_wake_answer(
    state: &State,
    head: &[u8],
    asked: &PublicKey,
    now: u64,
) -> Option<Vec<StoredWakeToken>> {
    match control::open(state, head, now).ok()? {
        (signer, Reply::WakeTokens(tokens)) if signer == *asked => Some(tokens),
        _ => None,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
