use super::*;
use crate::card::tests::state_at;
use crate::peer;
use crate::state::{Device, OldToken, identity_key, node_key};
use hf_crypto::keys::Signer;

const NOW: u64 = 1_700_000_000;
const DAY: u64 = 24 * 3600;

/// `state` with the device of `other`, which sends to it with `issued` and hears `token`.
fn pair(state: &mut State, other: &State, issued: u8, token: u8) {
    state.devices.push(Device {
        identity: hex::encode(identity_key(other).unwrap().public()),
        name: other.name.clone(),
        card: other.card.clone().unwrap(),
        issued: hex::encode([issued; 16]),
        token: hex::encode([token; 16]),
        ..Device::default()
    });
}

/// `a`, and `b` with a prekey of now while `a` holds its card of twenty days ago.
fn apart() -> (State, State) {
    let (mut a, mut b) = (state_at(NOW), state_at(NOW - 20 * DAY));
    pair(&mut a, &b, 1, 2);
    state::rotate(&mut b, NOW).unwrap();
    pair(&mut b, &a, 2, 1);
    (a, b)
}

fn node(state: &State) -> [u8; 32] {
    node_key(state).unwrap().public()
}

fn b_of(a: &State) -> Peer {
    peer::find(a, &a.devices[0].identity, NOW).unwrap()
}

#[test]
fn a_paired_device_gets_the_newest_prekey() {
    let (a, b) = apart();
    let peer = b_of(&a);
    let said = say(&b, &node(&a)).unwrap();
    assert_eq!(read(&peer, &peer.prekey, &said, NOW).unwrap().created, NOW);
}

#[test]
fn one_that_missed_a_rotation_of_the_token_gets_it_too() {
    let (a, mut b) = apart();
    b.devices[0].issued = hex::encode([9; 16]);
    b.devices[0].old_issued.push(OldToken {
        token: hex::encode([2; 16]).into(),
        until: u64::MAX,
        retired: false,
    });
    let peer = b_of(&a);
    let said = say(&b, &node(&a)).unwrap();
    assert!(read(&peer, &peer.prekey, &said, NOW).is_some());
    b.devices[0].old_issued[0].retired = true;
    let said = say(&b, &node(&a)).unwrap();
    assert!(read(&peer, &peer.prekey, &said, NOW).is_none());
}

#[test]
fn a_stranger_a_removed_device_and_an_ended_relation_get_nothing() {
    let (a, mut b) = apart();
    assert!(say(&b, &node(&state_at(NOW))).is_none(), "a stranger");
    b.devices[0].ended_by_peer = true;
    assert!(say(&b, &node(&a)).is_none(), "an ended relation");
    b.devices.clear();
    assert!(say(&b, &node(&a)).is_none(), "a removed device");
}

#[test]
fn a_replayed_prekey_is_refused() {
    let (a, mut b) = apart();
    let peer = b_of(&a);
    let new = say(&b, &node(&a)).unwrap();
    // What it said when its prekey was nine days younger than now, against one of today.
    let mut then = state_at(NOW - 9 * DAY);
    (then.identity, then.node) = (b.identity.clone(), b.node.clone());
    crate::card::replace_card(&mut then, NOW - 9 * DAY).unwrap();
    b.card = then.card;
    let old = say(&b, &node(&a)).unwrap();
    let held = read(&peer, &peer.prekey, &new, NOW).unwrap();
    assert!(
        read(&peer, &peer.prekey, &old, NOW).is_some(),
        "good by itself"
    );
    assert!(
        read(&peer, &held, &old, NOW).is_none(),
        "older than the held one"
    );
    // And one that is over, against the one of twenty days ago.
    assert!(read(&peer, &peer.prekey, &old, NOW + 6 * DAY).is_none());
}

#[test]
fn what_is_cut_or_not_a_box_is_refused() {
    let (a, b) = apart();
    let peer = b_of(&a);
    let said = say(&b, &node(&a)).unwrap();
    for bad in [&said[..said.len() - 1], &said[..1], &[], &[0; 64]] {
        assert!(read(&peer, &peer.prekey, bad, NOW).is_none());
    }
}
