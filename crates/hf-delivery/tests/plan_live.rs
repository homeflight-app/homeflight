//! Tests of the routes `plan()` picks: blocked, live and the sender's queue.

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use hf_delivery::plan::plan;
use hf_delivery::{
    Arrival, Block, Duty, PlanInput, Presence, Recipient, RelayCaps, Route, SenderContext,
    SenderKind, TOO_BIG, TargetKind,
};

fn input() -> PlanInput {
    PlanInput {
        sender: SenderContext {
            kind: SenderKind::Desktop,
            now: 1_000,
        },
        recipient: Recipient {
            kind: TargetKind::Desktop,
            person: false,
            background: true,
            wake: true,
            nse_budget: 8 * 1024 * 1024,
            name: "Living room".to_owned(),
        },
        presence: Presence::Online,
        wake_token_expires: Some(2_000),
        guardians: Vec::new(),
        relay: RelayCaps {
            mailbox: false,
            mailbox_max: 0,
            quota_left: Some(u64::MAX),
            quota_resets: 3_000,
        },
        prekey_created: 500,
        total_bytes: 4_000,
        first_time_with_person: false,
        direct_likely: Some(true),
        revoked: false,
        kind_supported: true,
    }
}

#[test]
fn online_arrives_now() {
    let p = plan(&input());
    assert_eq!(p.route, Route::Live);
    assert_eq!(p.arrival, Arrival::Now);
    assert_eq!(p.duty, Duty::Nothing);
    assert_eq!(p.blocked, None);
}

#[test]
fn unknown_is_never_now() {
    for presence in [Presence::Unknown, Presence::Offline, Presence::Asleep] {
        let mut i = input();
        i.presence = presence.clone();
        let p = plan(&i);
        assert_ne!(p.arrival, Arrival::Now, "{presence:?} is not online");
        assert_eq!(p.route, Route::SenderQueue);
    }
}

#[test]
fn revoked_blocks() {
    let mut i = input();
    i.revoked = true;
    let p = plan(&i);
    assert_eq!(p.blocked, Some(Block::Revoked));
    assert_eq!(p.route, Route::SenderQueue);
    assert_eq!(p.arrival, Arrival::WhenOpensApp);
    assert_eq!(p.duty, Duty::Nothing);
}

#[test]
fn old_app_blocks() {
    let mut i = input();
    i.kind_supported = false;
    let p = plan(&i);
    assert_eq!(p.blocked, Some(Block::UpdateNeeded));
    assert_eq!(p.route, Route::SenderQueue);
    assert_eq!(p.arrival, Arrival::WhenOpensApp);
    assert_eq!(p.duty, Duty::Nothing);
}

#[test]
fn too_big_blocks() {
    let mut i = input();
    i.total_bytes = TOO_BIG;
    assert_eq!(plan(&i).blocked, None, "exactly TOO_BIG fits");
    i.total_bytes = TOO_BIG + 1;
    let p = plan(&i);
    assert_eq!(p.blocked, Some(Block::TooBig));
    assert_eq!(p.route, Route::SenderQueue);
    assert_eq!(p.arrival, Arrival::WhenOpensApp);
    assert_eq!(p.duty, Duty::Nothing);
}

#[test]
fn quota_blocks_only_when_it_goes_through_the_relay() {
    let mut i = input();
    i.direct_likely = Some(false);
    i.relay.quota_left = Some(1_000);
    let p = plan(&i);
    assert_eq!(p.route, Route::SenderQueue);
    assert_eq!(p.arrival, Arrival::WhenDeviceOn);
    assert_eq!(p.duty, Duty::KeepThisDeviceOn);
    assert_eq!(p.blocked, Some(Block::QuotaToday(3_000)));

    i.relay.quota_left = Some(4_000);
    assert_eq!(plan(&i).blocked, None, "enough quota left");

    i.relay.quota_left = Some(1_000);
    i.direct_likely = Some(true);
    assert_eq!(plan(&i).blocked, None, "direct does not use the relay");

    i.direct_likely = None;
    let p = plan(&i);
    assert_eq!(p.blocked, None, "it may still go directly");
    assert_eq!((p.route, p.arrival), (Route::Live, Arrival::Unknown));
    assert_eq!(p.deadline, None);
    i.relay.quota_left = Some(4_000);
    assert_eq!(plan(&i).arrival, Arrival::Now, "it fits either way");

    i.direct_likely = Some(false);
    i.relay.quota_left = None;
    assert_eq!(plan(&i).blocked, None, "no quota reported");
}

#[test]
fn offline_pc_from_a_pc_waits_in_the_queue() {
    let mut i = input();
    i.presence = Presence::Offline;
    let p = plan(&i);
    assert_eq!(p.route, Route::SenderQueue);
    assert_eq!(p.arrival, Arrival::WhenDeviceOn);
    assert_eq!(p.duty, Duty::KeepThisDeviceOn);
    assert_eq!(p.blocked, None);

    i.sender.kind = SenderKind::Android;
    let p = plan(&i);
    assert_eq!(p.route, Route::SenderQueue);
    assert_eq!(p.arrival, Arrival::WhenDeviceOn);
    assert_eq!(p.duty, Duty::KeepThisDeviceOn);

    for kind in [SenderKind::IosApp, SenderKind::IosExtension] {
        i.sender.kind = kind;
        let p = plan(&i);
        assert_eq!(p.route, Route::SenderQueue);
        assert_eq!(p.arrival, Arrival::WhenOpensApp);
        assert_eq!(p.duty, Duty::TapWhenNotified);
    }
}

#[test]
fn first_time_with_a_person_needs_accept() {
    let mut i = input();
    i.recipient.person = true;
    i.first_time_with_person = true;
    assert!(plan(&i).needs_accept);

    i.recipient.person = false;
    assert!(!plan(&i).needs_accept, "an own device needs no accept");

    i.recipient.person = true;
    i.first_time_with_person = false;
    assert!(!plan(&i).needs_accept, "not the first time");

    i.first_time_with_person = true;
    i.revoked = true;
    assert!(plan(&i).needs_accept, "in a blocked plan too");
}

#[test]
fn a_quota_block_does_not_promise_now() {
    let mut i = input();
    i.direct_likely = Some(false);
    i.relay.quota_left = Some(1_000);
    let p = plan(&i);
    assert_eq!(p.blocked, Some(Block::QuotaToday(3_000)));
    assert_ne!(p.arrival, Arrival::Now);
    assert_eq!(p.route, Route::SenderQueue);
    assert_eq!(p.arrival, Arrival::WhenDeviceOn);
    assert_eq!(p.duty, Duty::KeepThisDeviceOn);
}
