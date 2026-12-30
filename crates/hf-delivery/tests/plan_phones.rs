//! Tests of sleeping phones, wake tokens, the small download and two taps.

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use hf_delivery::plan::plan;
use hf_delivery::{
    Arrival, Duty, GuardianState, PlanInput, Presence, Recipient, RelayCaps, Route, SenderContext,
    SenderKind, TargetKind,
};

fn input() -> PlanInput {
    PlanInput {
        sender: SenderContext {
            kind: SenderKind::Desktop,
            now: 1_000,
        },
        recipient: Recipient {
            kind: TargetKind::Ios,
            person: false,
            background: true,
            wake: true,
            nse_budget: 8 * 1024 * 1024,
            name: "Ana".to_owned(),
        },
        presence: Presence::Asleep,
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

fn guardian() -> GuardianState {
    GuardianState {
        name: "Office".to_owned(),
        online: true,
        max_bytes: u64::MAX,
        max_hold: 3_600,
        receivers: true,
    }
}

#[test]
fn android_asleep_arrives_in_seconds() {
    let mut i = input();
    i.recipient.kind = TargetKind::Android;
    let p = plan(&i);
    assert_eq!(p.route, Route::Live);
    assert_eq!(p.arrival, Arrival::InSeconds);
    assert_eq!(p.duty, Duty::Nothing);
    assert_ne!(p.arrival, Arrival::Now);
}

#[test]
fn iphone_asleep_small_is_in_seconds_never_now() {
    let mut i = input();
    i.total_bytes = i.recipient.nse_budget;
    let p = plan(&i);
    assert_eq!(p.route, Route::NseSmall);
    assert_eq!(p.arrival, Arrival::InSeconds);
    assert_eq!(p.duty, Duty::Nothing);
    assert_ne!(p.arrival, Arrival::Now);
}

#[test]
fn iphone_asleep_large_waits_for_the_tap() {
    let mut i = input();
    i.total_bytes = i.recipient.nse_budget + 1;
    let p = plan(&i);
    assert_eq!(p.route, Route::SenderQueue);
    assert_eq!(p.arrival, Arrival::WhenTapped);
    assert_eq!(p.duty, Duty::KeepThisDeviceOn);

    i.guardians = vec![guardian()];
    i.relay.mailbox = true;
    i.relay.mailbox_max = i.total_bytes;
    let p = plan(&i);
    assert_eq!(p.route, Route::Guardian("Office".to_owned()));
    assert_eq!(p.arrival, Arrival::WhenTapped);
    assert_eq!(p.duty, Duty::Nothing);
    assert_eq!(p.deadline, Some(4_600));

    i.guardians.clear();
    let p = plan(&i);
    assert_eq!(p.route, Route::ServerMailbox);
    assert_eq!(p.arrival, Arrival::WhenTapped);
    assert_eq!(p.duty, Duty::Nothing);
    assert_eq!(p.deadline, Some(1_000 + 24 * 60 * 60));
}

#[test]
fn expired_wake_token_waits_for_the_app() {
    let mut i = input();
    i.total_bytes = i.recipient.nse_budget + 1;
    for expires in [None, Some(1_000), Some(900)] {
        i.wake_token_expires = expires;
        let p = plan(&i);
        assert_eq!(p.route, Route::SenderQueue);
        assert_eq!(p.arrival, Arrival::WhenOpensApp);
    }
    i.wake_token_expires = Some(1_001);
    assert_eq!(plan(&i).arrival, Arrival::WhenTapped);
}

#[test]
fn no_notifications_waits_for_the_app() {
    let mut i = input();
    i.recipient.wake = false;
    let p = plan(&i);
    assert_eq!(p.route, Route::SenderQueue);
    assert_eq!(p.arrival, Arrival::WhenOpensApp);

    i.guardians = vec![guardian()];
    let p = plan(&i);
    assert_eq!(p.route, Route::Guardian("Office".to_owned()));
    assert_eq!(p.arrival, Arrival::WhenOpensApp);
}

#[test]
fn iphone_to_iphone_without_holders_is_two_taps() {
    for kind in [SenderKind::IosApp, SenderKind::IosExtension] {
        let mut i = input();
        i.sender.kind = kind;
        i.presence = Presence::Offline;
        i.recipient.background = false;
        let p = plan(&i);
        assert_eq!(p.route, Route::TwoTaps);
        assert_eq!(p.arrival, Arrival::TwoTaps);
        assert_eq!(p.duty, Duty::TapWhenNotified);
    }
}

#[test]
fn two_taps_is_never_used_when_a_guardian_fits() {
    let mut i = input();
    i.sender.kind = SenderKind::IosApp;
    i.presence = Presence::Offline;
    i.recipient.background = false;
    i.guardians = vec![guardian()];
    let p = plan(&i);
    assert_eq!(p.route, Route::Guardian("Office".to_owned()));
    assert_eq!(p.arrival, Arrival::WhenOpensApp);
}

/// A computer has no notification to open: the send waits for it to turn on.
#[test]
fn iphone_to_a_computer_is_never_two_taps() {
    for presence in [Presence::Unknown, Presence::Offline] {
        let mut i = input();
        i.sender.kind = SenderKind::IosApp;
        i.presence = presence;
        i.recipient.kind = TargetKind::Desktop;
        i.recipient.background = false;
        i.recipient.wake = false;
        let p = plan(&i);
        assert_eq!(p.route, Route::SenderQueue);
        assert_eq!(p.duty, Duty::TapWhenNotified);
        let phrases = hf_delivery::forecast(&p, &i);
        assert_eq!(phrases[0].key, "plan.off_notify_you");
    }
}

#[test]
fn an_iphone_that_cannot_be_woken_asks_for_two_taps() {
    let mut i = input();
    i.sender.kind = SenderKind::IosApp;
    i.presence = Presence::Offline;
    i.recipient.background = false;
    i.recipient.wake = false;
    let p = plan(&i);
    assert_eq!(p.route, Route::TwoTaps);
    assert_eq!(p.arrival, Arrival::TwoTaps);
    assert_eq!(p.duty, Duty::TapWhenNotified);
}
