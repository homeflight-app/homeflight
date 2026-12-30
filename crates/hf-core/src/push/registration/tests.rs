use super::*;
use crate::state::PairKind;

const NOW: u64 = 1_000_000;
const DAY: u64 = 24 * 3600;

fn device(identity: &str, platform: u64) -> Device {
    Device {
        identity: identity.into(),
        platform,
        ..Device::default()
    }
}

fn registration(issued: u64) -> Registration {
    received(PushRegistration {
        service: 2,
        token: format!("push {issued}"),
        topic: "project".into(),
        environment: 1,
        relay: "https://relay".into(),
        issued,
        valid_until: issued + 7 * DAY,
        ..PushRegistration::default()
    })
}

fn state() -> State {
    State {
        devices: vec![device("phone", 6), device("pc", 1)],
        ..State::default()
    }
}

fn kept(state: &State) -> Option<u64> {
    state.devices[0]
        .push_registration
        .as_ref()
        .map(|r| r.issued)
}

#[test]
fn a_registration_from_a_stranger_is_dropped() {
    let mut state = state();
    for from in ["stranger", "pc"] {
        assert!(!accept(&mut state, from, registration(NOW), NOW), "{from}");
    }
    assert!(state.devices.iter().all(|d| d.push_registration.is_none()));
}

#[test]
fn the_newest_is_kept_and_an_expired_or_future_one_is_not() {
    let mut state = state();
    assert!(!accept(
        &mut state,
        "phone",
        registration(NOW - 7 * DAY),
        NOW
    ));
    assert!(!accept(
        &mut state,
        "phone",
        registration(NOW + 2 * DAY + 1),
        NOW
    ));
    assert_eq!(kept(&state), None);
    assert!(accept(&mut state, "phone", registration(NOW), NOW));
    assert!(!accept(&mut state, "phone", registration(NOW - 1), NOW));
    assert_eq!(kept(&state), Some(NOW));
}

/// A wake token minted at `minted`.
fn token(minted: u64) -> StoredWakeToken {
    StoredWakeToken {
        bytes: minted.to_string(),
        expires: minted + DAY,
    }
}

fn held(state: &State) -> Vec<StoredWakeToken> {
    state.devices[0].wake_tokens.clone()
}

#[test]
fn another_push_token_drops_the_old_wake_tokens_and_not_those_handed_over_with_it() {
    let mut state = state();
    assert!(accept(&mut state, "phone", registration(NOW - DAY), NOW));
    // The new tokens arrive first.
    state.devices[0].wake_tokens = vec![token(NOW), token(NOW - 60), token(NOW - 61)];
    assert!(accept(&mut state, "phone", registration(NOW), NOW));
    assert_eq!(held(&state), [token(NOW), token(NOW - 60)]);
    // The registration arrives first.
    state.devices[0].wake_tokens = vec![token(NOW - DAY / 2)];
    assert!(accept(&mut state, "phone", registration(NOW + 1), NOW));
    assert!(held(&state).is_empty());
    state.devices[0].wake_tokens.push(token(NOW + 1));
    assert!(!accept(&mut state, "phone", registration(NOW + 1), NOW));
    assert_eq!(held(&state), [token(NOW + 1)]);
}

#[test]
fn a_registration_is_due_at_first_after_three_days_and_once_after_pairing() {
    let mut pc = device("pc", 1);
    pc.paired = NOW;
    assert!(due(&pc, NOW));
    pc.registered = NOW + 1;
    assert!(!due(&pc, NOW + 2));
    assert!(due(&pc, NOW + AGAIN));
    pc.registered = NOW + AGAIN;
    assert!(!due(&pc, NOW + AGAIN + STALE));
    assert!(due(&pc, NOW + AGAIN + STALE + 1));
}

#[test]
#[allow(clippy::unwrap_used)]
fn a_person_gets_no_registration_and_gives_none() {
    let mut relayed = crate::card::tests::state_at(NOW);
    crate::card::replace_card(&mut relayed, NOW).unwrap();
    let card = relayed.card.unwrap();
    let signed = SignedCard::decode(&hex::decode(&card).unwrap()).unwrap();
    let entry = &signed.unverified().relays[0];
    let mut named = registration(NOW);
    named.relay.clone_from(&entry.origin);
    named.mailbox = hex::encode(entry.mailbox);
    // The same devices each time: only the kind changes, so it is what decides.
    for (kind, own) in [(PairKind::Own, true), (PairKind::Person, false)] {
        let mut state = state();
        for device in &mut state.devices {
            device.kind = kind;
        }
        assert_eq!(targets(&state).count(), usize::from(own), "{kind:?}");
        let taken = accept(&mut state, "phone", registration(NOW), NOW);
        assert_eq!(taken, own, "{kind:?}");
        let phone = &mut state.devices[0];
        phone.card.clone_from(&card);
        phone.push_registration = Some(named.clone());
        assert_eq!(usable(phone, NOW).is_some(), own, "{kind:?}");
    }
}

#[test]
fn a_registration_from_before_the_push_token_was_taken_back_is_not_taken_again() {
    let mut state = state();
    state.devices[0].wake_from = NOW;
    assert!(!accept(&mut state, "phone", registration(NOW - 1), NOW));
    assert!(accept(&mut state, "phone", registration(NOW), NOW));
}

#[test]
fn a_registration_of_a_phone_that_ended_the_pair_is_not_kept() {
    let mut state = state();
    state.devices[0].ended_by_peer = true;
    assert!(!accept(&mut state, "phone", registration(NOW), NOW));
}
