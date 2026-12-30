//! A PC answering about its owner's sleeping phone, for a person the phone shared with it (wire §5.2
//! rule 6, §8.9): the phone's newest card's prekey, or a token to wake it.

use hf_crypto::ids::device_id;
use hf_crypto::prekey_box;
use hf_proto::common::PublicKey;
use hf_proto::identity::card::SignedCard;
use hf_proto::relay::{QueryKind, RelayQuery};
use hf_transport_relay::token_hash;

use crate::api::Core;
use crate::control::{self, Reply};
use crate::peer::Peer;
use crate::push::registration::{mint_with, usable};
use crate::state::{self, Device, SharedRelation, State, StoredWakeToken};

/// The relation and the phone a query is about: it carries the token the phone gave the person, and
/// names that phone. Nothing before the start-up wait is over (§3.5 rule 7).
pub(super) fn allowed<'a>(
    query: &RelayQuery,
    state: &'a State,
    open: bool,
) -> Option<(&'a SharedRelation, &'a Device)> {
    let shared = state.shared.iter().filter(|_| open).find(|s| {
        s.active
            && s.accepted
            && s.heard_lately(state::now())
            && state::token(&s.token_from_peer)
                .is_ok_and(|token| token_hash(&token) == query.token_hash)
    })?;
    let phone = state.own_device(&shared.from)?;
    let identity = PublicKey::try_from(hex::decode(&phone.identity).ok()?).ok()?;
    (device_id(&identity) == query.device).then_some((shared, phone))
}

/// The own device a card query of another own device is about, when it is a third one paired here, and
/// the token it was asked with.
pub(super) fn known<'a>(query: &RelayQuery, state: &'a State) -> Option<([u8; 16], &'a Device)> {
    if query.kind != QueryKind::Card {
        return None;
    }
    let found = |asker: &Device| Some((asker.identity.clone(), super::asked_with(asker, query)?));
    let (asker, token) = state.own_devices().find_map(found)?;
    let about = state.own_devices().find(|device| {
        let identity = hex::decode(&device.identity).ok();
        let identity = identity.and_then(|id| PublicKey::try_from(id).ok());
        identity.is_some_and(|id| device_id(&id) == query.device)
    })?;
    (about.identity != asker).then_some((token, about))
}

/// The box with the prekey of the stored card of `phone`, for the one asking with `token`.
pub(super) fn card(query: &RelayQuery, token: &[u8; 16], phone: &Device) -> Option<Vec<u8>> {
    let card = SignedCard::decode(&hex::decode(&phone.card).ok()?).ok()?;
    prekey_box::seal(token, &query.device, &card.unverified().prekey).ok()
}

/// A token that wakes the phone for this relation, from its registration.
pub(super) async fn mint(
    core: &Core,
    state: &State,
    shared: &SharedRelation,
    phone: &Device,
) -> Option<StoredWakeToken> {
    let held = usable(phone, state::now())?;
    let token = mint_with(core, state, held, &phone.identity, shared.relation).await;
    token.ok().flatten()
}

/// The `wake-tokens` head for the person, sealed to the card the phone shared: never to anything the
/// query says.
pub(super) fn sealed(
    state: &State,
    shared: &SharedRelation,
    token: StoredWakeToken,
) -> Option<Vec<u8>> {
    let now = state::now();
    let card = SignedCard::decode(&hex::decode(shared.card.as_str()).ok()?).ok()?;
    let token_to_peer = state::token(&shared.token_to_peer).ok()?;
    let person = Peer::of_card(&card, token_to_peer, now).ok()?;
    let answer = Reply::WakeTokens(vec![token]);
    control::seal(state, &person, &answer, now)
        .ok()
        .map(|sealed| sealed.1)
}
