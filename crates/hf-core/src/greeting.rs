//! What a device says of itself on every direct connection (wire.md §6.2 rule 8): its newest prekey, in
//! the box a card query gets (§8.9), so that two devices that have not met for two weeks can seal to
//! each other with no relay.

use std::time::Duration;

use hf_crypto::prekey_box;
use hf_proto::common::Verified;
use hf_proto::identity::card::SignedCard;
use hf_proto::identity::prekey::Prekey;

use crate::net;
use crate::peer::Peer;
use crate::renew;
use crate::service::links::Endpoint;
use crate::state::{self, State};

/// The longest wait for the other side to be connected and say it.
const WAIT: Duration = Duration::from_secs(10);

fn card(text: &str) -> Option<SignedCard> {
    SignedCard::decode(&hex::decode(text).ok()?).ok()
}

/// What this device says to the node `to`: a box for each token it may ask the relay with, each after its
/// length in two bytes. `None` for a node that is not in the newest card of a paired device, or whose
/// relation ended.
pub(crate) fn say(state: &State, to: &[u8; 32]) -> Option<Vec<u8>> {
    let mut current = state.devices.iter().filter(|d| !d.ended_by_peer);
    let peer =
        current.find(|d| card(&d.card).is_some_and(|c| c.unverified().iroh.node_id == *to))?;
    let own = state::device_id_of(state).ok()?;
    let mine = card(state.card.as_deref()?)?;
    let mut said = Vec::new();
    for token in peer.known_tokens(state::now()) {
        let sealed = prekey_box::seal(&token, &own, &mine.unverified().prekey).ok()?;
        said.extend(u16::try_from(sealed.len()).ok()?.to_be_bytes());
        said.extend(sealed);
    }
    (!said.is_empty()).then_some(said)
}

/// The prekey in what `peer` `said`, when one of its boxes opens and passes the checks of
/// [`renew::answered`] against the prekey `held`.
fn read(
    peer: &Peer,
    held: &Verified<Prekey>,
    mut said: &[u8],
    now: u64,
) -> Option<Verified<Prekey>> {
    loop {
        let (length, rest) = said.split_first_chunk()?;
        let (sealed, rest) = rest.split_at_checked(u16::from_be_bytes(*length).into())?;
        if let Ok(fresh) = renew::answered(&peer.name, &peer.token, held, sealed, now) {
            return Some(fresh);
        }
        said = rest;
    }
}

/// A prekey to seal with, from `peer` itself over the direct path. Not asked of one whose relation ended:
/// with it, this device's card, which has its prekey, would go there.
pub(crate) async fn heard(
    direct: Option<&Endpoint>,
    state: &State,
    peer: &Peer,
    held: &Verified<Prekey>,
    now: u64,
) -> Option<Verified<Prekey>> {
    let identity = hex::encode(held.identity);
    let mut ended = state.devices.iter().filter(|d| d.ended_by_peer);
    if ended.any(|d| d.identity == identity) {
        return None;
    }
    let addr = net::addr(state, &peer.node).ok()?;
    let said = direct?.greeting(&addr, |said| read(peer, held, said, now));
    tokio::time::timeout(WAIT, said).await.ok()?
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
