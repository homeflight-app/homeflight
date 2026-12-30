//! Tests of the prekey age rule: the wait `plan()` promises never outlives the prekey.

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use hf_delivery::plan::{plan, shortened};
use hf_delivery::{
    Arrival, Block, Duty, GuardianState, MAX_WAIT, PlanInput, Presence, Recipient, RelayCaps,
    Route, SenderContext, SenderKind, TargetKind,
};

const DAY: u64 = 24 * 60 * 60;

fn input() -> PlanInput {
    let now = 30 * DAY;
    PlanInput {
        sender: SenderContext {
            kind: SenderKind::Desktop,
            now,
        },
        recipient: Recipient {
            kind: TargetKind::Desktop,
            person: false,
            background: true,
            wake: true,
            nse_budget: 8 * 1024 * 1024,
            name: "Living room".to_owned(),
        },
        presence: Presence::Offline,
        wake_token_expires: Some(now + 1_000),
        guardians: Vec::new(),
        relay: RelayCaps {
            mailbox: false,
            mailbox_max: 0,
            quota_left: Some(u64::MAX),
            quota_resets: now + 2_000,
        },
        prekey_created: now,
        total_bytes: 4_000,
        first_time_with_person: false,
        direct_likely: Some(true),
        revoked: false,
        kind_supported: true,
    }
}

/// The same input with a prekey created `age` days before `now`.
fn aged(i: &PlanInput, age: u64) -> PlanInput {
    let mut i = i.clone();
    i.prekey_created = i.sender.now - age * DAY;
    i
}

#[test]
fn fresh_prekey_gives_seven_days() {
    let i = input();
    let p = plan(&i);
    assert_eq!(p.route, Route::SenderQueue);
    assert_eq!(p.deadline, Some(i.sender.now + MAX_WAIT));
    assert_eq!(p.blocked, None);
    assert!(!shortened(&p, i.sender.now));
}

#[test]
fn ten_day_old_prekey_gives_four_days() {
    let mut i = aged(&input(), 10);
    let p = plan(&i);
    assert_eq!(p.route, Route::SenderQueue);
    assert_eq!(p.deadline, Some(i.sender.now + 4 * DAY));
    assert_eq!(p.blocked, None);
    assert!(shortened(&p, i.sender.now));

    i.guardians = vec![GuardianState {
        name: "Office".to_owned(),
        online: true,
        max_bytes: u64::MAX,
        max_hold: MAX_WAIT,
        receivers: true,
    }];
    assert_eq!(
        plan(&i).deadline,
        Some(i.sender.now + 4 * DAY),
        "the guardian's seven days are cut by the prekey"
    );

    i.guardians.clear();
    i.relay.mailbox = true;
    i.relay.mailbox_max = i.total_bytes;
    i.sender.kind = SenderKind::IosApp;
    assert_eq!(
        plan(&i).deadline,
        Some(i.sender.now + DAY),
        "the mailbox's day is shorter than the four days left"
    );
}

#[test]
fn shortened_is_true_only_for_the_prekey() {
    let i = input();
    assert!(
        !shortened(&plan(&i), i.sender.now),
        "the whole seven days are left"
    );

    let mut live = i.clone();
    live.presence = Presence::Online;
    assert!(
        !shortened(&plan(&live), live.sender.now),
        "nothing waits, so nothing is shortened"
    );

    let ten = aged(&i, 10);
    assert!(shortened(&plan(&ten), ten.sender.now), "four days are left");

    let dead = aged(&i, 15);
    let p = plan(&dead);
    assert_eq!(p.deadline, Some(dead.sender.now));
    assert_eq!(p.blocked, None, "it is not blocked, it just cannot wait");
    assert!(shortened(&p, dead.sender.now));
}

#[test]
fn arrives_now_has_no_deadline() {
    for age in [0, 10, 15] {
        let mut i = aged(&input(), age);
        i.presence = Presence::Online;
        let p = plan(&i);
        assert_eq!(p.route, Route::Live);
        assert_eq!(p.arrival, Arrival::Now);
        assert_eq!(p.deadline, None, "age {age} days");
        assert_eq!(p.duty, Duty::Nothing);
        assert!(!shortened(&p, i.sender.now));
    }
}

#[test]
fn a_blocked_plan_keeps_its_block() {
    let mut i = aged(&input(), 15);
    i.revoked = true;
    let p = plan(&i);
    assert_eq!(p.blocked, Some(Block::Revoked));
    assert_eq!(p.deadline, Some(i.sender.now));
}
