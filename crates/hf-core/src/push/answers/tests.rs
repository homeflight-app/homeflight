use hf_proto::common::SendToken;

use super::*;
use crate::push::PushIdentity;
use crate::state::{PairKind, SharedRelation};
use hf_crypto::ids::device_id;

const TOKEN: SendToken = [7; 16];
const NOW: u64 = 1_700_000_000;

fn phone(accepted: bool) -> State {
    let seed = hex::encode([3; 32]);
    let asker = Device {
        identity: hex::encode([2; 32]),
        kind: PairKind::Person,
        issued: hex::encode(TOKEN),
        accepted,
        ..Device::default()
    };
    State {
        identity: seed,
        push: Some(PushIdentity {
            service: 2,
            token: "push".into(),
            topic: "project".into(),
            sandbox: false,
            platform: 6,
            keys_issued: 0,
        }),
        devices: vec![asker],
        ..State::default()
    }
}

fn asking(state: &State, kind: QueryKind) -> RelayQuery {
    RelayQuery {
        kind,
        token_hash: token_hash(&TOKEN),
        device: state::device_id_of(state).unwrap(),
        ..RelayQuery::default()
    }
}

#[test]
fn a_query_for_another_device_gets_nothing() {
    let state = phone(true);
    for kind in [QueryKind::Card, QueryKind::WakeToken] {
        let mut query = asking(&state, kind);
        assert!(may_answer(&query, &state, true).is_some());
        query.device = [9; 16];
        assert!(may_answer(&query, &state, true).is_none());
    }
}

#[test]
fn only_an_accepted_and_current_relation_of_a_phone_gets_a_wake_token() {
    let mut state = phone(false);
    let query = asking(&state, QueryKind::WakeToken);
    assert!(
        may_answer(&query, &state, true).is_none(),
        "not accepted yet"
    );
    state.devices[0].accepted = true;
    state.devices[0].ended_by_peer = true;
    assert!(may_answer(&query, &state, true).is_none(), "ended");
    state.devices[0].ended_by_peer = false;
    state.push = None;
    assert!(may_answer(&query, &state, true).is_none(), "not a phone");
}

#[test]
fn repeated_queries_mint_once() {
    let (mut limits, asked) = (Limits::default(), ([1; 32], QueryKind::WakeToken));
    assert!(matches!(limits.turn(asked, "push", NOW), Turn::Mint));
    let token = StoredWakeToken {
        bytes: "aa".into(),
        expires: NOW + 100,
    };
    limits.keep(asked, "push".into(), token.clone(), NOW);
    assert!(matches!(limits.turn(asked, "push", NOW + 9), Turn::Refused));
    for at in [NOW + 10, NOW + 599] {
        assert!(matches!(limits.turn(asked, "push", at), Turn::Again(t) if t == token));
    }
    assert!(matches!(limits.turn(asked, "push", NOW + 609), Turn::Mint));
    limits.keep(asked, "push".into(), token, NOW + 609);
    let moved = limits.turn(asked, "another", NOW + 619);
    assert!(matches!(moved, Turn::Mint), "a new push token");
}

#[test]
fn card_and_wake_queries_have_separate_limits() {
    let mut limits = Limits::default();
    for kind in [QueryKind::Card, QueryKind::WakeToken] {
        assert!(matches!(limits.turn(([1; 32], kind), "", NOW), Turn::Mint));
        assert!(matches!(
            limits.turn(([1; 32], kind), "", NOW),
            Turn::Refused
        ));
    }
    let other = limits.turn(([2; 32], QueryKind::Card), "", NOW);
    assert!(matches!(other, Turn::Mint), "another relation");
}

/// A PC whose owner's phone shared one person with it, and that person's query about the phone.
fn pc() -> (State, RelayQuery) {
    let identity = [4; 32];
    let phone = Device {
        identity: hex::encode(identity),
        ..Device::default()
    };
    let shared = SharedRelation {
        from: phone.identity.clone(),
        token_from_peer: hex::encode(TOKEN).into(),
        active: true,
        accepted: true,
        ..SharedRelation::default()
    };
    let state = State {
        identity: hex::encode([3; 32]),
        devices: vec![phone],
        shared: vec![shared],
        ..State::default()
    };
    let query = RelayQuery {
        device: device_id(&identity),
        ..asking(&state, QueryKind::WakeToken)
    };
    (state, query)
}

#[test]
fn a_query_for_another_device_than_the_sharer_gets_nothing() {
    let (state, mut query) = pc();
    assert!(may_answer(&query, &state, true).is_some());
    query.device = [9; 16];
    assert!(may_answer(&query, &state, true).is_none());
}

#[test]
fn nothing_is_answered_about_a_phone_before_the_start_up_wait() {
    let (state, mut query) = pc();
    for kind in [QueryKind::Card, QueryKind::WakeToken] {
        query.kind = kind;
        assert!(may_answer(&query, &state, false).is_none());
    }
}

#[test]
fn a_shared_relation_that_ended_or_was_never_accepted_answers_nothing() {
    let (mut state, query) = pc();
    state.shared[0].accepted = false;
    assert!(may_answer(&query, &state, true).is_none());
    state.shared[0].accepted = true;
    state.shared[0].active = false;
    assert!(may_answer(&query, &state, true).is_none());
}
