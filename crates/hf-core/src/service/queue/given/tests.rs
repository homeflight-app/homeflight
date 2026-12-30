//! What is owed, to whom and until when.

use super::*;
use crate::state::{Device, PairKind};

const NOW: u64 = 1000;

fn owed(to: &str, transfer: u8) -> Owed {
    Owed {
        to: to.into(),
        transfer: [transfer; 16],
        hash: [2; 32],
        until: NOW + 1,
        of: None,
        receipt: Some("aa".into()),
        target: String::new(),
        cancel: false,
        went: 0,
        next: None,
    }
}

/// This device's own `ack`, an order to delete.
fn order(to: &str, transfer: u8) -> Owed {
    Owed {
        receipt: None,
        ..owed(to, transfer)
    }
}

fn all(given: &Given, to: &str, now: u64, at: Instant) -> Vec<Owed> {
    given.due(&HashSet::from([to.to_owned()]), now, at)
}

fn due(given: &Given, to: &str, now: u64) -> Vec<u8> {
    let due = all(given, to, now, Instant::now());
    due.into_iter().map(|o| o.transfer[0]).collect()
}

fn listed(given: &Given) -> Vec<u8> {
    given.owed().iter().map(|o| o.transfer[0]).collect()
}

fn opened(home: &Path) -> Given {
    let given = Given::default();
    given.open(home);
    given
}

#[test]
fn what_is_owed_waits_for_its_guardian() {
    let given = Given::default();
    given.took("b", [1; 16], 4);
    assert_eq!((given.last("b", [1; 16]), given.last("c", [1; 16])), (4, 0));
    assert_eq!(given.takers([1; 16]), ["b"]);
    given.forget([1; 16]);
    assert!(given.takers([1; 16]).is_empty());
    given.owe(order("b", 1));
    assert!(due(&given, "c", NOW).is_empty());
    assert_eq!(due(&given, "b", NOW), [1]);
    assert!(due(&given, "b", NOW).is_empty(), "it is being said");
}

#[test]
fn a_cut_loses_nothing_that_was_being_said() {
    let tmp = tempfile::TempDir::new().unwrap();
    let given = opened(tmp.path());
    given.owe(order("b", 1));
    given.owe(order("b", 2));
    let at = Instant::now();
    let said = all(&given, "b", NOW, at);
    assert_eq!(said.len(), 2);
    given.said(&said[0], true, at);
    given.owe(order("c", 3));
    // Cut here: the second was on its way.
    assert_eq!(listed(&opened(tmp.path())), [2, 3]);
    given.said(&said[1], false, at);
    assert_eq!(due(&given, "b", NOW), [2], "it did not go: at once");
    given.said(&said[1], true, at);
    assert_eq!(listed(&opened(tmp.path())), [3]);
}

#[test]
fn a_receipt_is_owed_until_its_sender_confirms_it() {
    let tmp = tempfile::TempDir::new().unwrap();
    let given = opened(tmp.path());
    let to = hex::encode([7; 32]);
    given.owe(owed(&to, 1));
    let mut at = Instant::now();
    assert!(given.watched(NOW, at).is_empty(), "an own device greets");
    let mut waits = Vec::new();
    for _ in 0..12 {
        let said = all(&given, &to, NOW, at);
        assert_eq!(said.len(), 1);
        given.said(&said[0], true, at);
        assert!(all(&given, &to, NOW, at).is_empty(), "at once");
        assert!(given.watched(NOW, at).is_empty());
        let from = at;
        while given.watched(NOW, at).is_empty() {
            at += Duration::from_mins(1);
            assert!(at - from < Duration::from_hours(7), "never again");
        }
        waits.push((at - from).as_secs() / 60);
    }
    assert_eq!(waits, [1, 2, 4, 8, 16, 32, 64, 128, 256, 360, 360, 360]);
    assert_eq!(listed(&opened(tmp.path())), [1]);
    given.settled(&[7; 32], [1; 16]);
    assert!(listed(&opened(tmp.path())).is_empty());
}

#[test]
fn an_ack_of_a_guardian_does_not_take_back_the_order_to_delete() {
    let given = Given::default();
    let to = hex::encode([7; 32]);
    given.owe(order(&to, 1));
    given.settled(&[7; 32], [1; 16]);
    assert_eq!(listed(&given), [1]);
}

#[test]
fn what_is_owed_has_an_end_and_one_device_does_not_push_out_another() {
    let tmp = tempfile::TempDir::new().unwrap();
    let given = opened(tmp.path());
    given.owe(owed("b", 200));
    for n in 0..100 {
        given.owe(owed("a", n));
    }
    let theirs: Vec<u8> = (68..100).collect();
    assert_eq!(due(&given, "a", NOW), theirs, "the newest");
    given.owe(owed("b", 200));
    assert_eq!(given.owed().len(), 33, "once");
    assert!(due(&given, "b", NOW + 1).is_empty(), "its time passed");
    assert!(listed(&opened(tmp.path())).is_empty(), "on disk too");
    for n in 0..=255 {
        given.owe(owed(&(n / 16).to_string(), n));
    }
    given.owe(owed("b", 1));
    assert_eq!(given.owed().len(), OWED);
    assert_eq!(due(&given, "0", NOW).len(), 15, "the oldest left");
    given.settled(&[7; 32], [1; 16]);
    assert_eq!(due(&given, "b", NOW), [1]);
}

#[test]
fn what_is_owed_goes_with_the_devices_it_is_about() {
    let device = |identity: &str, kind| Device {
        identity: identity.into(),
        kind,
        ..Device::default()
    };
    let state = State {
        devices: vec![
            device("a", PairKind::Own),
            device("c", PairKind::Own),
            device("p", PairKind::Person),
        ],
        ..State::default()
    };
    let about = |owed: Owed, target: &str| Owed {
        target: target.into(),
        ..owed
    };
    let without = |gone: &str| {
        let mut state = state.clone();
        state.devices.retain(|d| d.identity != gone);
        state
    };
    let receipt = about(owed("a", 1), "c");
    let to_mine = about(order("a", 1), "c");
    let to_person = about(order("a", 1), "p");
    for (owed, gone) in [
        (receipt, ["a", "c"]),
        (to_mine, ["a", "c"]),
        (to_person, ["a", "p"]),
    ] {
        assert!(owed.stands(&state, NOW));
        for gone in gone {
            assert!(!owed.stands(&without(gone), NOW), "{gone}");
        }
    }
    // Of a person whose relation this device was not told, or no more.
    let person = Owed {
        of: Some("c".into()),
        ..owed("p", 1)
    };
    assert!(!person.stands(&state, NOW));
}
