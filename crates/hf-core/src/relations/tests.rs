use super::*;
use hf_crypto::envelope::PrekeySecret;
use hf_crypto::keys::{IdentityKey, Signer};
use hf_proto::identity::card::{Card, RelayEntry};
use hf_proto::identity::prekey::Prekey;

use crate::state::{Device, PairKind, Secret, SharedGrant, State};

const PHONE: &str = "aa";
const OTHER: &str = "bb";

fn state() -> State {
    let own = |identity: &str| Device {
        identity: identity.into(),
        ..Device::default()
    };
    let person = Device {
        identity: "cc".into(),
        kind: PairKind::Person,
        ..Device::default()
    };
    State {
        devices: vec![own(PHONE), own(OTHER), person],
        ..State::default()
    }
}

fn said(from: &str, id: u16, active: bool, counter: u64) -> SharedRelation {
    let mut relation = Id16::default();
    relation[..2].copy_from_slice(&id.to_be_bytes());
    let secret = |text: &str| Secret::from(text.to_owned());
    SharedRelation {
        heard: 0,
        from: from.into(),
        relation,
        card: secret("c4rd"),
        token_to_peer: secret("t0"),
        token_from_peer: secret("t1"),
        grant: None,
        active,
        counter,
        accepted: false,
    }
}

#[test]
fn a_lower_counter_is_ignored() {
    let mut state = state();
    assert_eq!(merge(&mut state, said(PHONE, 1, true, 5)), Merge::Saved);
    for counter in [4, 5] {
        let old = said(PHONE, 1, true, counter);
        assert_eq!(merge(&mut state, old), Merge::Held);
    }
    assert_eq!(state.shared[0].counter, 5);
    assert_eq!(merge(&mut state, said(PHONE, 1, true, 6)), Merge::Saved);
    assert_eq!(state.shared[0].counter, 6);
}

#[test]
fn accepted_follows_the_newest_and_ends_with_the_relation() {
    let mut state = state();
    merge(&mut state, said(PHONE, 1, true, 5));
    for (active, counter) in [(true, 6), (false, 7)] {
        let new = SharedRelation {
            accepted: true,
            ..said(PHONE, 1, active, counter)
        };
        assert_eq!(merge(&mut state, new), Merge::Saved);
        assert_eq!(state.shared[0].accepted, active);
    }
}

#[test]
fn inactive_is_final() {
    let mut state = state();
    assert_eq!(merge(&mut state, said(PHONE, 1, false, 5)), Merge::Saved);
    assert_eq!(merge(&mut state, said(PHONE, 1, true, 9)), Merge::Held);
    let kept = &state.shared[0];
    assert!(!kept.active && kept.card.is_empty() && kept.token_to_peer.is_empty());
}

#[test]
fn inactive_wins_over_a_higher_counter() {
    let mut state = state();
    merge(&mut state, said(PHONE, 1, true, 9));
    assert_eq!(merge(&mut state, said(PHONE, 1, false, 5)), Merge::Saved);
    assert!(!state.shared[0].active);
    assert!(state.shared[0].token_from_peer.is_empty());
}

#[test]
fn another_own_device_cannot_overwrite() {
    let mut state = state();
    merge(&mut state, said(PHONE, 1, true, 5));
    for active in [true, false] {
        let theirs = said(OTHER, 1, active, 9);
        assert_eq!(merge(&mut state, theirs), Merge::Dropped);
    }
    assert_eq!(state.shared, [said(PHONE, 1, true, 5)]);
}

#[test]
fn relation_sync_from_a_person_is_dropped() {
    let mut state = state();
    for from in ["cc", "dd"] {
        assert_eq!(merge(&mut state, said(from, 1, true, 5)), Merge::Dropped);
    }
    assert!(state.shared.is_empty());
}

#[test]
fn only_a_persons_relation_is_read() {
    let message = |relation_type| RelationSync {
        relation: [1; 16],
        relation_type,
        card: hf_proto::common::Signed::default(),
        token_to_peer: [2; 16],
        token_from_peer: [3; 16],
        grant: None,
        active: true,
        counter: 1,
        accepted: false,
        ext: Ext::default(),
    };
    assert!(from_wire(&message(1), &[9; 32]).is_none());
    assert!(from_wire(&message(2), &[9; 32]).is_some());
}

#[test]
fn bounds_hold() {
    let mut state = state();
    let mut big = said(PHONE, 999, true, 1);
    big.card = "0".repeat(CARD_MAX + 1).into();
    assert_eq!(merge(&mut state, big), Merge::Dropped);
    for id in 0..64 {
        assert_eq!(merge(&mut state, said(PHONE, id, true, 9)), Merge::Saved);
    }
    assert_eq!(merge(&mut state, said(PHONE, 64, true, 9)), Merge::Full);
    // An unknown ended one is forgotten and evicts nothing.
    merge(&mut state, said(PHONE, 3, false, 7));
    merge(&mut state, said(PHONE, 2, false, 8));
    let before = state.shared.clone();
    assert_eq!(merge(&mut state, said(PHONE, 65, false, 9)), Merge::Held);
    assert_eq!(state.shared, before);
    // Another device's new one takes no place of this one's.
    for id in 100..164 {
        merge(&mut state, said(OTHER, id, true, 9));
    }
    assert_eq!(merge(&mut state, said(OTHER, 164, true, 9)), Merge::Full);
    // The oldest ended one of the same sharer makes room.
    assert_eq!(merge(&mut state, said(PHONE, 66, true, 9)), Merge::Saved);
    let held = |id| {
        state
            .shared
            .iter()
            .any(|s| s.relation == said("", id, true, 0).relation)
    };
    assert!(!held(3) && held(2) && held(66));
    assert_eq!(state.shared.len(), 128);
}

#[test]
fn the_counter_passes_one_from_the_future() {
    assert_eq!(next(5, 1000), 1000);
    assert_eq!(next(5000, 1000), 5001);
}

#[test]
fn debug_output_holds_no_token() {
    let shared = said(PHONE, 1, true, 5);
    let reply = crate::control::Reply::RelationSync {
        shared: Box::new(shared.clone()),
        envelope: Id16::default(),
        hash: Default::default(),
    };
    let mut state = state();
    state.shared.push(shared.clone());
    state.devices[0].synced.insert("5ec4e7".into(), 1);
    let all = format!("{shared:?} {reply:?} {state:?}");
    for secret in ["c4rd", "t0", "t1", "5ec4e7"] {
        assert!(!all.contains(&format!("\"{secret}\"")), "{secret}");
    }
}

#[test]
fn an_entry_not_heard_again_is_ignored_and_then_deleted() {
    let day = 24 * 3600;
    let mut state = State::default();
    state.shared.push(SharedRelation {
        active: true,
        ..SharedRelation::default()
    });
    // One from before this was kept is stamped, not deleted.
    assert!(age(&mut state, 100 * day));
    assert!(state.shared[0].heard_lately(107 * day - 1));
    assert!(!state.shared[0].heard_lately(107 * day));
    assert!(!age(&mut state, 114 * day - 1) && state.shared.len() == 1);
    assert!(age(&mut state, 114 * day) && state.shared.is_empty());
}

#[test]
fn a_shared_grant_reaches_the_other_pc_as_it_is_and_no_other() {
    let key = IdentityKey::generate().unwrap();
    let prekey = key.sign(Prekey {
        identity: key.public(),
        created: 1_700_000_000,
        recipient: PrekeySecret::generate().recipient(),
        ..Prekey::default()
    });
    let card = key.sign(Card {
        identity: key.public(),
        name: "b".into(),
        platform: 1,
        prekey,
        relays: vec![RelayEntry {
            origin: "https://relay.example".into(),
            ..RelayEntry::default()
        }],
        ..Card::default()
    });
    let token = || Secret::from(hex::encode([4; 16]));
    for grant in [
        None,
        Some(SharedGrant {
            folder: [5; 16],
            label: "photos".into(),
        }),
    ] {
        let shared = SharedRelation {
            card: hex::encode(card.encode()).into(),
            token_to_peer: token(),
            token_from_peer: token(),
            grant: grant.clone(),
            ..said(PHONE, 1, true, 5)
        };
        let wire = RelationSync::decode(&to_wire(&shared).unwrap()).unwrap();
        assert_eq!(from_wire(&wire, &[9; 32]).unwrap().grant, grant);
    }
}
