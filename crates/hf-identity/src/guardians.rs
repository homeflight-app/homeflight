//! Guardian PCs (wire.md §3.5 rule 2, §5.2): the paired device of a relation vouches for its owner's
//! guardian PCs, and the contact treats their identities as devices of the same relation for holds, card
//! and wake-token query answers, and `peer-removed` only.
//!
//! Sans-IO: the caller owns the cards, sends the control map and gives the clock that verifies them
//! (§3.2 rule 3): senders seal to a guardian's card, so a prekey from the future is rejected.

use std::collections::{BTreeMap, BTreeSet};

use hf_crypto::verify;
use hf_proto::Error;
use hf_proto::common::PublicKey;
use hf_proto::control::{self, Control};
use hf_proto::identity::card::SignedCard;
use hf_proto::limits::GUARDIANS_PER_MESSAGE;

use crate::tokens::replaces;

/// The guardian PCs of the peer's owner, as one relation of mine knows them.
#[derive(Debug, Clone, Default)]
pub struct Guardians {
    /// The `issued` of the list held; `None` until the paired device sends one.
    issued: Option<u64>,
    listed: BTreeMap<PublicKey, SignedCard>,
    /// Guardians removed for the relation: nothing more is sent to them and nothing signed by them is
    /// accepted, and a later `guardians` does not bring one back (§3.5 rule 3).
    dropped: BTreeSet<PublicKey>,
}

impl Guardians {
    /// The `guardians` control a paired device sends: the current cards of its owner's guardian PCs and
    /// when it was issued (§3.5 rule 2, §7.2 type 19). Keeps the newest card of each identity, keeps at most
    /// [`GUARDIANS_PER_MESSAGE`], and drops a card that does not verify with `now` (§3.2 rule 3).
    ///
    /// # Errors
    /// `BadRequest` when more than [`GUARDIANS_PER_MESSAGE`] cards remain to send.
    pub fn announce(
        now: u64,
        cards: impl IntoIterator<Item = SignedCard>,
        issued: u64,
    ) -> Result<control::Guardians, Error> {
        let mut newest: BTreeMap<PublicKey, SignedCard> = BTreeMap::new();
        for card in cards {
            let who = card.unverified().identity;
            if verify::card(card.clone(), now).is_err() {
                continue;
            }
            let seq = card.unverified().seq;
            if newest
                .get(&who)
                .is_none_or(|held| seq > held.unverified().seq)
            {
                newest.insert(who, card);
            }
        }
        if newest.len() as u64 > GUARDIANS_PER_MESSAGE {
            return Err(Error::BadRequest);
        }
        Ok(control::Guardians {
            cards: newest.into_values().collect(),
            issued,
            ..control::Guardians::default()
        })
    }

    /// Takes a `guardians` control from `from`, which must be `paired` (§3.5 rule 2): a later `issued`
    /// replaces the list; an earlier or equal one is ignored, unless the one held is more than 48 h ahead.
    /// A card that does not verify or belongs to a guardian already dropped is left out. Returns whether it was taken.
    /// `now` verifies the cards (§3.2 rule 3).
    pub fn accept(
        &mut self,
        now: u64,
        paired: &PublicKey,
        from: &PublicKey,
        message: &control::Guardians,
    ) -> bool {
        let issued = message.issued;
        let taken = self.issued.is_none_or(|held| replaces(issued, held, now));
        if from != paired || !taken {
            return false;
        }
        self.issued = Some(issued);
        self.listed = BTreeMap::new();
        for card in &message.cards {
            let Ok(verified) = verify::card(card.clone(), now) else {
                continue;
            };
            let who = verified.identity;
            if self.dropped.contains(&who) {
                continue;
            }
            let newest = self
                .listed
                .get(&who)
                .is_none_or(|held| verified.seq > held.unverified().seq);
            if newest {
                self.listed.insert(who, card.clone());
            }
        }
        true
    }

    /// Whether `who` is one of the guardian PCs listed for this relation: it may hold envelopes for the
    /// peer and answer its card and wake-token queries, and it may send a `peer-removed` (§3.5 rule 2).
    #[must_use]
    pub fn is_guardian(&self, who: &PublicKey) -> bool {
        self.listed.contains_key(who)
    }

    /// Whether `who` may send `control` to this relation as a guardian: only `wake-tokens`, a `card-update`
    /// of its own card, a `peer-removed`, and a `decline` or `error` for a hold it took (§3.5 rule 2). The
    /// contact never sends files to it as a destination and never takes it for the person.
    #[must_use]
    pub fn may_send(&self, who: &PublicKey, control: &Control) -> bool {
        self.is_guardian(who)
            && matches!(
                control,
                Control::WakeTokens(_)
                    | Control::CardUpdate(_)
                    | Control::Decline(_)
                    | Control::Error(_)
            )
    }

    /// The cards of the listed guardians, by identity.
    pub fn cards(&self) -> impl Iterator<Item = (&PublicKey, &SignedCard)> {
        self.listed.iter()
    }

    /// Drops `who` for good: the caller learnt that it was removed. Its card goes too, so nothing more
    /// is sent to it.
    pub fn drop(&mut self, who: &PublicKey) {
        self.dropped.insert(*who);
        self.listed.remove(who);
    }
}
