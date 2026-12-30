//! How often a relation is answered (wire §8.9): the relay limits the queries waiting, not their rate.

use std::collections::HashMap;

use hf_proto::relay::QueryKind;

use crate::state::StoredWakeToken;

/// The shortest time between two answers of one relation. A card costs nothing to answer, and a send may
/// need it again at once after a cut.
const fn apart(kind: QueryKind) -> u64 {
    match kind {
        QueryKind::Card => 1,
        QueryKind::WakeToken => 10,
    }
}

/// How long one token is handed out again.
const SAME: u64 = 600;

/// A relation, by the hash of the token it asks with, and what it asks for.
pub(crate) type Asked = ([u8; 32], QueryKind);

/// What a query that may be answered gets.
pub(crate) enum Turn {
    /// No head.
    Refused,
    /// An answer; for wake tokens, a new one.
    Mint,
    /// The token it got a while ago.
    Again(StoredWakeToken),
}

#[derive(Default)]
struct Slot {
    /// When it was last answered.
    answered: Option<u64>,
    /// The last token, the push token it wakes and when it was minted.
    kept: Option<(String, u64, StoredWakeToken)>,
}

/// In memory only: one entry for each relation and kind that was asked, so as many as tokens issued.
#[derive(Default)]
pub(crate) struct Limits(HashMap<([u8; 32], bool), Slot>);

impl Limits {
    fn slot(&mut self, (hash, kind): Asked) -> &mut Slot {
        self.0.entry((hash, kind == QueryKind::Card)).or_default()
    }

    /// Takes the turn of a query at `now`; `push` is the push token a kept one must wake.
    pub(crate) fn turn(&mut self, asked: Asked, push: &str, now: u64) -> Turn {
        let slot = self.slot(asked);
        if slot
            .answered
            .is_some_and(|at| now < at.saturating_add(apart(asked.1)))
        {
            return Turn::Refused;
        }
        slot.answered = Some(now);
        match &slot.kept {
            Some((to, at, token)) if to == push && now < at.saturating_add(SAME) => {
                Turn::Again(token.clone())
            }
            _ => Turn::Mint,
        }
    }

    /// Keeps the token minted at `now` to wake `push`.
    pub(crate) fn keep(&mut self, asked: Asked, push: String, token: StoredWakeToken, now: u64) {
        self.slot(asked).kept = Some((push, now, token));
    }
}
