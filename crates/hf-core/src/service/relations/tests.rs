use super::*;
use crate::state::PairKind;

fn ended(token: &str, counter: u64) -> Ending {
    Ending {
        relation: [1; 16],
        identity: "cc".into(),
        name: "c".into(),
        card: String::new().into(),
        prekey: String::new(),
        token: token.to_owned().into(),
        counter,
        at: 1000,
        own: false,
    }
}

fn pc(paired: u64) -> Device {
    Device {
        identity: "dd".into(),
        kind: PairKind::Own,
        platform: 1,
        paired,
        ..Device::default()
    }
}

fn state(devices: Vec<Device>, ending: Ending) -> State {
    State {
        devices,
        ending: vec![ending],
        ..State::default()
    }
}

#[test]
fn the_unsent_token_goes_after_thirty_days() {
    let mut state = state(vec![pc(1)], ended("t0", 2000));
    assert!(!tidy(&mut state, 1000 + 30 * KEPT_FOR - 1));
    assert!(tidy(&mut state, 1000 + 30 * KEPT_FOR));
    assert!(state.ending[0].token.is_empty());
}

#[test]
fn an_older_relation_is_numbered_before_it_is_sent() {
    let person = |identity: &str, ended_by_peer| Device {
        identity: identity.into(),
        kind: PairKind::Person,
        ended_by_peer,
        ..Device::default()
    };
    let mut state = State {
        devices: vec![person("cc", false), person("ee", true)],
        ..State::default()
    };
    assert!(tidy(&mut state, 1000));
    assert!(state.devices[0].sync_counter > 0);
    assert_eq!(state.devices[1].sync_counter, 0);
}

#[test]
fn an_ending_stays_until_every_pc_acknowledged() {
    let mut state = state(vec![pc(1)], ended("", 2000));
    assert!(!tidy(&mut state, 1000 + KEPT_FOR * 9));
    let relation = hex::encode([1; 16]);
    state.devices[0].synced.insert(relation, 2000);
    assert!(tidy(&mut state, 1000));
    assert!(state.ending.is_empty());
}

#[test]
fn an_ending_does_not_wait_for_a_pc_paired_later() {
    let mut state = state(vec![pc(1001)], ended("", 2000));
    assert!(tidy(&mut state, 1000));
    assert!(state.ending.is_empty());
}

#[test]
fn with_no_pc_an_ending_stays_a_day() {
    let mut state = state(Vec::new(), ended("", 2000));
    assert!(!tidy(&mut state, 1000 + KEPT_FOR - 1));
    assert!(tidy(&mut state, 1000 + KEPT_FOR));
    assert!(state.ending.is_empty());
}

#[test]
fn an_ack_is_taken_only_from_its_pc_and_newest_send() {
    let told = Told::default();
    let key = ("dd".to_owned(), [1; 16]);
    let (old, new) = (([2; 16], [3; 32]), ([4; 16], [5; 32]));
    told.sent(key.clone(), 7, old, 100);
    told.sent(key.clone(), 8, new, 100);
    assert_eq!(told.acked("dd", old), None);
    assert_eq!(told.acked("ee", new), None);
    assert_eq!(told.acked("dd", new), Some(([1; 16], 8)));
    assert!(!told.due(&key, 8, 8, true, 100 + AGAIN - 1));
    assert!(told.due(&key, 8, 8, false, 100 + AGAIN));
    assert!(told.due(&key, 9, 8, false, 100));
}

#[test]
fn a_send_nobody_took_goes_at_the_next_look() {
    let told = Told::default();
    let key = ("dd".to_owned(), [1; 16]);
    let (old, new) = (([2; 16], [3; 32]), ([4; 16], [5; 32]));
    told.sent(key.clone(), 7, new, 100);
    told.unsent(&key, old);
    assert!(!told.due(&key, 7, 0, false, 100));
    told.unsent(&key, new);
    assert!(told.due(&key, 7, 0, false, 100));
}

#[test]
fn the_wait_doubles_up_to_an_hour() {
    let told = Told::default();
    let key = ("dd".to_owned(), [1; 16]);
    let envelope = ([2; 16], [3; 32]);
    for _ in 0..20 {
        told.sent(key.clone(), 7, envelope, 0);
    }
    assert!(!told.due(&key, 7, 0, false, WAIT_MAX - 1));
    assert!(told.due(&key, 7, 0, false, WAIT_MAX));
    assert!(!told.due(&key, 7, 0, true, WAIT_HEARD - 1));
    assert!(told.due(&key, 7, 0, true, WAIT_HEARD));
}

/// A PC paired again has an empty `synced`, whatever the memory says it acknowledged.
#[test]
fn the_state_says_what_was_acknowledged() {
    let told = Told::default();
    let key = ("dd".to_owned(), [1; 16]);
    let envelope = ([2; 16], [3; 32]);
    told.sent(key.clone(), 7, envelope, 100);
    assert!(told.acked("dd", envelope).is_some());
    assert!(told.due(&key, 7, 0, false, 100 + WAIT_MAX));
    assert!(!told.due(&key, 7, 7, false, 100 + WAIT_MAX));
}

#[test]
fn an_ending_that_goes_leaves_nothing_in_synced() {
    let mut state = state(vec![pc(1)], ended("", 2000));
    let relation = hex::encode([1; 16]);
    state.devices[0].synced.insert(relation, 2000);
    state.devices[0].synced.insert("kept".into(), 5);
    assert!(tidy(&mut state, 1000));
    let left: Vec<_> = state.devices[0].synced.keys().collect();
    assert_eq!(left, ["kept"]);
}
