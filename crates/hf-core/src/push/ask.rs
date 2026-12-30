//! A person asking the PCs of a phone's owner for what the sleeping phone cannot say (wire §5.2 rule 6,
//! §8.9): its newest prekey, or a token to wake it. Each listed guardian is asked at its own mailbox,
//! with the token of the relation and the phone's device id.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use hf_crypto::ids::device_id;
use hf_delivery::plan::{PlanInput, Presence};
use hf_proto::common::{Id16, PublicKey, SendToken, Verified};
use hf_proto::identity::card::SignedCard;
use hf_proto::identity::prekey::Prekey;
use hf_proto::relay::QueryKind;
use hf_transport_relay::{ClientError, RelaySender};

use super::answers::open_wake_answer;
use super::wake::sender;
use crate::api::Core;
use crate::guardian::persons;
use crate::peer::Peer;
use crate::pipe;
use crate::renew::{self, CardQuery};
use crate::state::{self, State, StoredWakeToken};

/// The shortest time between two queries of one kind to one guardian about one peer.
const APART: u64 = 600;

/// The longest wait for one answer: the relay itself gives up after 10 s.
const WAIT: Duration = Duration::from_secs(12);

/// The longest wait for one card, which a PC has at hand: a send waits for it.
const CARD_WAIT: Duration = Duration::from_secs(4);

/// The guardian, the peer and whether it was the card that was asked.
type Key = (PublicKey, PublicKey, bool);

/// When each guardian was last asked, in memory only.
#[derive(Default)]
pub(crate) struct Asked(Mutex<HashMap<Key, u64>>);

impl Asked {
    /// Takes the turn to ask `guardian` about `peer` at `now`.
    fn take(&self, guardian: PublicKey, peer: PublicKey, kind: QueryKind, now: u64) -> bool {
        let mut asked = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        asked.retain(|_, at| now < at.saturating_add(APART));
        let key = (guardian, peer, kind == QueryKind::Card);
        if asked.contains_key(&key) {
            return false;
        }
        asked.insert(key, now);
        true
    }
}

/// The guardians the person `of`, hex, listed, each with its card.
fn listed(state: &State, of: &str) -> Vec<(PublicKey, SignedCard)> {
    let found = persons::listed(state, of).into_iter();
    found
        .filter_map(|(id, card)| Some((hex::decode(id).ok()?.try_into().ok()?, card)))
        .collect()
}

/// Where the guardian of `card` is asked, with the token `token`.
fn target(
    state: &State,
    identity: PublicKey,
    card: &SignedCard,
    token: SendToken,
) -> Option<pipe::Target> {
    let own = state.relay.as_ref().map(|r| r.url.as_str());
    let relays = &card.unverified().relays;
    let entry = relays.iter().find(|r| Some(r.origin.as_str()) == own);
    let entry = entry.or_else(|| relays.first())?;
    (entry.mailbox != [0; 16]).then(|| pipe::Target {
        mailbox: entry.mailbox,
        token,
        identity,
        origin: entry.origin.clone(),
    })
}

struct Guardian(RelaySender);

impl CardQuery for Guardian {
    async fn card_query(
        &self,
        mailbox: &Id16,
        send_token: &SendToken,
        device: &Id16,
    ) -> Result<Option<Vec<u8>>, ClientError> {
        let asked = self.0.card_query(mailbox, send_token, device);
        let answered = tokio::time::timeout(CARD_WAIT, asked).await;
        answered.unwrap_or(Err(ClientError::Transport))
    }
}

/// A prekey of `peer` newer than the stored one, from the first of its guardians that has one, checked
/// as an answer of the peer itself is: it must be signed by the peer's pinned identity.
pub(crate) async fn prekey(
    asked: &Asked,
    state: &State,
    peer: &Peer,
    now: u64,
) -> Option<Verified<Prekey>> {
    let about = peer.prekey.identity;
    for (guardian, card) in listed(state, &hex::encode(about)) {
        let Some(to) = target(state, guardian, &card, peer.token) else {
            continue;
        };
        if !asked.take(guardian, about, QueryKind::Card, now) {
            continue;
        }
        let Ok(relay) = sender(state, &to.origin) else {
            continue;
        };
        let relay = Guardian(relay);
        let found = renew::fresh_prekey(&peer.name, &to, &peer.prekey, Some(&relay), now).await;
        if let Ok(fresh) = found {
            return Some(fresh);
        }
    }
    None
}

impl Core {
    /// Asks the guardians of the person `identity`, hex, for a wake token when its phone sleeps and
    /// none is left; whether one was kept.
    pub(crate) async fn ask_guardians(
        &self,
        state: &State,
        identity: &str,
        input: &PlanInput,
    ) -> bool {
        let now = state::now();
        let holds = input.wake_token_expires.is_some_and(|at| at > now);
        if !input.recipient.person || input.presence != Presence::Asleep || holds {
            return false;
        }
        // Only a trusted phone's token is kept.
        let Some(phone) = state.trusted_device(identity) else {
            return false;
        };
        let peer = hex::decode(identity)
            .ok()
            .and_then(|id| PublicKey::try_from(id).ok());
        let (Some(peer), Ok(token)) = (peer, state::token(&phone.token)) else {
            return false;
        };
        for (guardian, card) in listed(state, identity) {
            let Some(to) = target(state, guardian, &card, token) else {
                continue;
            };
            if !self
                .inner
                .asked
                .take(guardian, peer, QueryKind::WakeToken, now)
            {
                continue;
            }
            let Ok(relay) = sender(state, &to.origin) else {
                continue;
            };
            let about = device_id(&peer);
            let asked = relay.wake_token_query(&to.mailbox, &to.token, &about);
            let Ok(Ok(Some(head))) = tokio::time::timeout(WAIT, asked).await else {
                continue;
            };
            let tokens = open_wake_answer(state, &head, &guardian, state::now());
            if let Some(tokens) = tokens
                && self.keep_answered(identity, tokens).await
            {
                return true;
            }
        }
        false
    }

    /// Keeps the tokens a guardian minted on the phone's entry, never on the guardian's.
    async fn keep_answered(&self, phone: &str, tokens: Vec<StoredWakeToken>) -> bool {
        let now = state::now();
        let fresh: Vec<_> = tokens.into_iter().filter(|t| t.expires > now).collect();
        if fresh.is_empty() {
            return false;
        }
        let kept = self.change_peer(phone, |state, at| {
            super::refill::keep(&mut state.devices[at].wake_tokens, fresh, now);
        });
        // What is not saved is asked again after the limit.
        kept.await.is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_and_wake_queries_of_the_asker_have_separate_limits() {
        let asked = Asked::default();
        let (guardian, peer) = ([1; 32], [2; 32]);
        for kind in [QueryKind::Card, QueryKind::WakeToken] {
            assert!(asked.take(guardian, peer, kind, 1000));
            assert!(!asked.take(guardian, peer, kind, 1599));
        }
        assert!(
            asked.take([3; 32], peer, QueryKind::Card, 1599),
            "another guardian"
        );
        assert!(asked.take(guardian, peer, QueryKind::Card, 1600));
    }
}
