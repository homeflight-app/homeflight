use super::*;
use crate::history::Outbox;
use hf_delivery::Action;

const NOW: u64 = 1_000_000;

fn limited(retry_after: Option<u64>) -> Error {
    Error::Relay(ClientError::Relay {
        code: hf_proto::Error::RateLimited,
        retry_after,
        quota: None,
    })
}

#[test]
fn the_wait_doubles_up_to_an_hour() {
    let mut wait = 0;
    let waits: Vec<u64> = (0..8)
        .map(|_| {
            wait = next_wait(wait, &Error::Relay(ClientError::Transport));
            wait
        })
        .collect();
    assert_eq!(waits, [60, 120, 240, 480, 960, 1920, 3600, 3600]);
}

#[test]
fn what_a_relay_says_is_bounded() {
    assert_eq!(next_wait(0, &limited(None)), LIMITED);
    assert_eq!(next_wait(0, &limited(Some(90))), 90);
    assert_eq!(next_wait(0, &limited(Some(0))), 1);
    assert_eq!(next_wait(0, &limited(Some(u64::MAX))), AGAIN);
    let after = next_wait(u64::MAX, &Error::Relay(ClientError::Transport));
    assert_eq!(after, RETRY_MAX);
}

#[test]
fn a_token_is_used_until_it_is_more_than_a_day_short() {
    let expires = NOW + LIFE;
    assert!(usable(expires, expires, NOW));
    assert!(usable(expires, expires + DAY, NOW));
    assert!(!usable(expires, expires + DAY + 1, NOW));
    assert!(usable(NOW + 1, NOW + 1, NOW));
    assert!(!usable(NOW, NOW, NOW), "ended");
}

fn record(id: &str, state: SendState, deadline: u64) -> Record {
    Record {
        id: id.into(),
        direction: Direction::Sent,
        peer: "peer".into(),
        peer_name: String::new(),
        names: Vec::new(),
        bytes: 0,
        state,
        updated: NOW,
        folder: None,
        path: None,
        outbox: Some(Outbox {
            files: Vec::new(),
            expires: deadline,
            held_by: None,
            both_open: false,
            mailed_until: 0,
            manifest_hash: None,
        }),
        note: None,
        action: Action::Show,
    }
}

/// The send the watch of "peer" names, when `posted` was named before.
fn named(records: &[Record], posted: Option<&str>) -> Option<String> {
    named_but(records, posted, &[])
}

/// [`named`], with the pushes of `still` going on.
fn named_but(records: &[Record], posted: Option<&str>, still: &[&str]) -> Option<String> {
    let slot = Slot {
        posted: posted.map(|id| (id.into(), NOW + 1)),
        again: Instant::now(),
        failed: 0,
        limited: false,
    };
    let slots = HashMap::from([("peer".to_owned(), slot)]);
    let wanted = wanted(
        records,
        &slots,
        &still.iter().map(|id| (*id).to_owned()).collect(),
        NOW,
    );
    wanted.get("peer").map(|(send, _)| send.id.clone())
}

#[test]
fn the_latest_deadline_is_named_and_a_send_being_tried_stays() {
    let waiting = SendState::Waiting(WaitReason::DeviceOn);
    let early = record("early", waiting.clone(), NOW + 10);
    let late = record("late", waiting.clone(), NOW + 20);
    for both in [[early.clone(), late.clone()], [late.clone(), early.clone()]] {
        assert_eq!(named(&both, None).as_deref(), Some("late"));
    }
    let tried = record("late", SendState::Sending(0), NOW + 20);
    let both = [early.clone(), tried];
    assert_eq!(named(&both, Some("late")).as_deref(), Some("late"));
    assert_eq!(named(&both, None).as_deref(), Some("early"));
    let over = record("over", waiting, NOW);
    assert_eq!(named(&[over], None), None);
}

#[test]
fn a_new_connection_brings_the_posts_forward_each_at_its_moment() {
    let now = Instant::now();
    let after = |again: u64, limited: bool| {
        let slot = Slot {
            posted: None,
            again: now + Duration::from_secs(again),
            failed: 0,
            limited,
        };
        let mut slots = HashMap::from([("peer".to_owned(), slot)]);
        sooner(&mut slots, now);
        slots["peer"].again - now
    };
    let mut waits: Vec<Duration> = (0..200).map(|_| after(AGAIN, false)).collect();
    waits.sort();
    assert!(waits[199] <= SPREAD, "{:?}", waits[199]);
    // Two hundred devices do not come together: half of them on each side of the middle, more or less.
    let early = waits.iter().filter(|w| **w < SPREAD / 2).count();
    assert!((50..=150).contains(&early), "{early} of 200");
    assert!(after(0, false).is_zero(), "never later");
    assert_eq!(after(AGAIN, true), Duration::from_secs(AGAIN));
}

#[test]
fn a_send_told_as_waiting_while_its_push_goes_on_gets_no_watch() {
    let told = [record(
        "a",
        SendState::Waiting(WaitReason::DeviceOn),
        NOW + 10,
    )];
    assert_eq!(named_but(&told, None, &["a"]), None);
    // One posted before is not taken for ended.
    assert_eq!(named_but(&told, Some("a"), &["a"]).as_deref(), Some("a"));
    assert_eq!(named(&told, None).as_deref(), Some("a"), "it ended");
}
