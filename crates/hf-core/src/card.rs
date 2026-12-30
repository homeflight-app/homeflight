//! This device's signed card as a pairing brings it (§3.3, §9.5).

use hf_crypto::envelope::PrekeySecret;
use hf_crypto::ids::mailbox_id;
use hf_crypto::keys::{MailboxKey, Signer};
use hf_crypto::verify;
use hf_pairing::Local;
use hf_proto::identity::card::{Card, Guardian, IrohNode, RelayEntry, SignedCard, TABLET};
use hf_proto::identity::prekey::Prekey;

use crate::api::Platform;
use crate::error::Error;
use crate::state::{State, identity_key, node_key, seed};

/// 1 is Linux in the card's platform list (§3.3): what a state that does not say is taken for.
const PLATFORM_LINUX: u64 = 1;

/// The card feature of a device that holds for others (§3.3 key 5).
pub(crate) const GUARDS: u64 = 16;

/// The card feature of a device that receives in the background (§3.3 key 5).
const BACKGROUND: u64 = 19;

/// How far key 1 of the guardian moves before the card says so again.
const ROOM_STEP: u64 = 1024 * 1024 * 1024;

/// The card this device brings to a pairing (§9.5).
///
/// # Errors
/// `Usage` before `init`, `relay set` or the first pairing; `Proto` for a card that does not verify.
pub fn local(state: &State, now: u64) -> Result<Local, Error> {
    let card = hex::decode(state.card.as_deref().ok_or_else(no_card)?)?;
    let card = verify::card(SignedCard::decode(&card)?, now)?;
    Ok(Local {
        identity: identity_key(state)?,
        card,
        send_token: hf_crypto::random::bytes::<16>()?,
        wake_tokens: None,
    })
}

fn no_card() -> Error {
    Error::Usage("this computer has no card yet: run `hf-cli relay set <url>`".into())
}

/// The sequence the next card of this home gets (§3.3 key 2).
fn next_seq(state: &State) -> Result<u64, Error> {
    match state.card.as_deref() {
        Some(text) => Ok(SignedCard::decode(&hex::decode(text)?)?.unverified().seq + 1),
        None => Ok(1),
    }
}

/// What the card `state` holds says of the guardian.
fn announced(state: &State) -> Result<Option<Guardian>, Error> {
    let Some(text) = state.card.as_deref() else {
        return Ok(None);
    };
    let signed = SignedCard::decode(&hex::decode(text)?)?;
    Ok(signed.unverified().guardian.clone())
}

/// Whether this device offers to hold for others: never with a push identity, which only a phone has.
fn guards(state: &State) -> bool {
    state.settings.guardian && state.push.is_none()
}

/// Key 11 of the next card: with the guardian on, `room` bytes, or what the card held says without it.
fn guardian(state: &State, room: Option<u64>) -> Result<Option<Guardian>, Error> {
    if !guards(state) {
        return Ok(None);
    }
    Ok(match room {
        Some(max_bytes) => Some(Guardian {
            max_bytes,
            max_hold: crate::guardian::LONGEST,
            ..Guardian::default()
        }),
        None => announced(state)?,
    })
}

/// Whether a new card is due: there is none, or the guardian was switched or has another `room`.
///
/// # Errors
/// `Proto` for a card that does not decode.
pub(crate) fn outdated(state: &State, room: u64) -> Result<bool, Error> {
    let said = announced(state)?;
    let moved = match (guards(state), said) {
        (true, Some(said)) => said.max_bytes.abs_diff(room) > ROOM_STEP,
        (on, said) => on != said.is_some(),
    };
    Ok(state.card.is_none() || moved)
}

/// What this device says it can do; `guards` when it holds for others.
fn features(state: &State, guards: bool) -> Vec<u64> {
    // Files, controls, notes and iroh; holding for others.
    let mut features = vec![1, 2, 3, 18];
    if guards {
        features.push(GUARDS);
    }
    let push = state.push.as_ref();
    if push.is_some_and(|p| p.platform == Platform::Android as u64) {
        features.push(BACKGROUND);
    }
    if state.tablet {
        features.push(TABLET);
    }
    features.sort_unstable();
    features
}

/// This device's card (§3.3), signed at `seq` with the relay and mailbox state holds.
fn signed_card(state: &State, now: u64, seq: u64, room: Option<u64>) -> Result<SignedCard, Error> {
    let relay = state
        .relay
        .as_ref()
        .ok_or_else(|| Error::Usage("set a relay first: `hf-cli relay set <url>`".into()))?;
    let key = identity_key(state)?;
    let node = node_key(state)?;
    let mailbox = MailboxKey::from_seed(&seed(&state.mailbox)?);
    let mailbox_key = mailbox.public();
    let newest = state
        .prekeys
        .last()
        .ok_or_else(|| Error::Usage("this computer has no prekeys".into()))?;
    let prekey_secret = PrekeySecret::from_secret(&newest.secret)?;
    let prekey = key.sign(Prekey {
        identity: key.public(),
        created: newest.created,
        recipient: prekey_secret.recipient(),
        ..Prekey::default()
    });
    let guardian = guardian(state, room)?;
    Ok(key.sign(Card {
        identity: key.public(),
        seq,
        name: state.name.clone(),
        platform: match state.platform {
            0 => PLATFORM_LINUX,
            platform => platform,
        },
        features: features(state, guardian.is_some()),
        wake: state.push.as_ref().map_or(0, |p| p.service),
        prekey,
        iroh: IrohNode {
            node_id: node.public(),
            created: now,
            ..IrohNode::default()
        },
        relays: vec![RelayEntry {
            origin: relay.url.clone(),
            mailbox: mailbox_id(&mailbox_key),
            mailbox_key,
            ..RelayEntry::default()
        }],
        guardian,
        // Only an iPhone or iPad has a notification extension that downloads.
        nse_budget: match state.platform {
            4 | 5 => state.nse_budget(),
            _ => 0,
        },
        issued: now,
        ..Card::default()
    }))
}

/// Replaces `state.card` with the next card of this home (§3.3 key 2).
///
/// # Errors
/// `Usage` when there is no relay to put in the card; `Proto` when a signature does not verify.
pub fn replace_card(state: &mut State, now: u64) -> Result<(), Error> {
    next_card(state, now, None)
}

/// [`replace_card`] for a guardian that now has `room` bytes.
///
/// # Errors
/// As [`replace_card`].
pub(crate) fn next_card(state: &mut State, now: u64, room: Option<u64>) -> Result<(), Error> {
    let card = signed_card(state, now, next_seq(state)?, room)?;
    verify::card(card.clone(), now)?;
    state.card = Some(hex::encode(card.encode()));
    Ok(())
}

/// Keeps what this device runs and replaces a card that says another platform. Returns whether the
/// state changed.
///
/// # Errors
/// As [`replace_card`].
pub(crate) fn on_platform(
    state: &mut State,
    platform: u64,
    tablet: bool,
    now: u64,
) -> Result<bool, Error> {
    if (state.platform, state.tablet) == (platform, tablet) {
        return Ok(false);
    }
    state.platform = platform;
    state.tablet = tablet;
    if let Some(text) = state.card.as_deref() {
        let signed = SignedCard::decode(&hex::decode(text)?)?;
        let card = signed.unverified();
        if card.platform != platform || card.features.contains(&TABLET) != tablet {
            replace_card(state, now)?;
        }
    }
    Ok(true)
}

/// Whether the card this home holds already names `relay_url` and the mailbox of `state`.
///
/// # Errors
/// `Usage` for a seed that is not 32 bytes of hex; `Proto` for a card that does not decode.
fn names_relay(state: &State, relay_url: &str) -> Result<bool, Error> {
    let Some(text) = state.card.as_deref() else {
        return Ok(false);
    };
    let signed = SignedCard::decode(&hex::decode(text)?)?;
    let Some(entry) = signed.unverified().relays.first() else {
        return Ok(false);
    };
    let mailbox = MailboxKey::from_seed(&seed(&state.mailbox)?).public();
    Ok(entry.origin == relay_url && entry.mailbox == mailbox_id(&mailbox))
}

/// Makes the card this home's relay and mailbox ask for (§3.3 keys 2 and 10): keeps it when it already
/// names them, replaces it otherwise, saying the guardian has `room` bytes. Returns whether the card
/// changed.
///
/// # Errors
/// As [`replace_card`].
pub fn refresh_card(state: &mut State, now: u64, room: u64) -> Result<bool, Error> {
    let relay = state
        .relay
        .as_ref()
        .ok_or_else(|| Error::Usage("set a relay first: `hf-cli relay set <url>`".into()))?;
    if names_relay(state, &relay.url)? {
        return Ok(false);
    }
    next_card(state, now, Some(room))?;
    Ok(true)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
pub(crate) mod tests {
    use super::*;
    use crate::state::{self, PrekeyEntry, Relay, State};

    const DAY: u64 = 24 * 3600;

    pub(crate) fn state_at(t: u64) -> State {
        use age::secrecy::ExposeSecret;
        let hex32 = || hex::encode(hf_crypto::random::bytes::<32>().unwrap());
        let mut state = State {
            name: "a".into(),
            identity: hex32(),
            mailbox: hex32(),
            node: hex32(),
            prekeys: vec![PrekeyEntry {
                created: t,
                secret: PrekeySecret::generate()
                    .to_secret()
                    .expose_secret()
                    .to_owned(),
            }],
            relay: Some(Relay {
                url: "https://relay.example".into(),
                ..Relay::default()
            }),
            ..State::default()
        };
        replace_card(&mut state, t).unwrap();
        state
    }

    fn card_of(state: &State) -> SignedCard {
        SignedCard::decode(&hex::decode(state.card.as_deref().unwrap()).unwrap()).unwrap()
    }

    #[test]
    fn rotates_after_seven_days() {
        let t = 1_700_000_000;
        let mut state = state_at(t);
        let before = card_of(&state).unverified().seq;
        assert!(!state::rotate(&mut state, t + 6 * DAY).unwrap());
        assert_eq!(state.prekeys.len(), 1);
        assert!(state::rotate(&mut state, t + 7 * DAY).unwrap());
        assert_eq!(state.prekeys.len(), 2);
        let card = card_of(&state);
        assert_eq!(card.unverified().seq, before + 1);
        assert_eq!(card.unverified().prekey.unverified().created, t + 7 * DAY);
    }

    #[test]
    fn keeps_a_secret_fourteen_days_and_48_hours() {
        let t = 1_700_000_000;
        let mut state = state_at(t);
        state::rotate(&mut state, t + 14 * DAY + 47 * 3600).unwrap();
        assert!(state.prekeys.iter().any(|e| e.created == t));
        state::rotate(&mut state, t + 14 * DAY + 49 * 3600).unwrap();
        assert!(state.prekeys.iter().all(|e| e.created != t));
    }

    #[test]
    fn a_tablet_says_so_beside_its_platform() {
        let t = 1_700_000_000;
        let mut state = state_at(t);
        assert!(on_platform(&mut state, 6, false, t).unwrap());
        let phone = card_of(&state).unverified().clone();
        assert_eq!(phone.shown_platform(), 6);
        // The app of before gave 6 for a tablet too.
        assert!(on_platform(&mut state, 6, true, t).unwrap());
        let tablet = card_of(&state).unverified().clone();
        assert_eq!((tablet.platform, tablet.shown_platform()), (6, 7));
        assert_eq!(tablet.seq, phone.seq + 1);
        assert!(!on_platform(&mut state, 6, true, t).unwrap());
        assert_eq!(card_of(&state).unverified(), &tablet);
    }

    #[test]
    fn never_drops_the_newest() {
        let t = 1_700_000_000;
        let mut state = state_at(t);
        state::rotate(&mut state, t + 30 * DAY).unwrap();
        assert_eq!(state.prekeys.len(), 1);
        assert_eq!(state.prekeys[0].created, t + 30 * DAY);
    }
}
