//! Tests of the guardian PC and server mailbox routes `plan()` picks.

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use hf_delivery::plan::plan;
use hf_delivery::{
    Arrival, Duty, GuardianState, MAX_WAIT, PlanInput, Presence, Recipient, RelayCaps, Route,
    SenderContext, SenderKind, TargetKind,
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
        presence: Presence::Offline,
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

fn guardian(name: &str, online: bool, max_bytes: u64, max_hold: u64) -> GuardianState {
    GuardianState {
        name: name.to_owned(),
        online,
        max_bytes,
        max_hold,
        receivers: true,
    }
}

#[test]
fn off_pc_with_a_guardian_is_held() {
    let mut i = input();
    i.guardians = vec![guardian("Office", true, 4_000, 3_600)];
    let p = plan(&i);
    assert_eq!(p.route, Route::Guardian("Office".to_owned()));
    assert_eq!(p.arrival, Arrival::WhenDeviceOn);
    assert_eq!(p.duty, Duty::Nothing);
    assert_eq!(p.deadline, Some(4_600));
    assert_eq!(p.blocked, None);

    i.recipient.kind = TargetKind::Ios;
    let p = plan(&i);
    assert_eq!(p.route, Route::Guardian("Office".to_owned()));
    assert_eq!(p.arrival, Arrival::WhenOpensApp, "a phone opens the app");
    i.recipient.kind = TargetKind::Android;
    assert_eq!(plan(&i).arrival, Arrival::WhenOpensApp);

    i.recipient.kind = TargetKind::Desktop;
    i.guardians = vec![
        guardian("Off", false, 4_000, 3_600),
        guardian("Small", true, 3_999, 3_600),
        guardian("Office", true, 4_000, 3_600),
        guardian("Attic", true, 9_000, 3_600),
    ];
    assert_eq!(
        plan(&i).route,
        Route::Guardian("Office".to_owned()),
        "the first fitting guardian is taken"
    );
}

#[test]
fn a_guardian_that_is_off_is_not_used() {
    let mut i = input();
    i.guardians = vec![guardian("Office", false, 4_000, 3_600)];
    let p = plan(&i);
    assert_eq!(p.route, Route::SenderQueue);
    assert_eq!(p.arrival, Arrival::WhenDeviceOn);
    assert_eq!(p.deadline, Some(1_000 + MAX_WAIT));
}

#[test]
fn a_guardian_too_small_is_not_used() {
    let mut i = input();
    i.guardians = vec![guardian("Office", true, 3_999, 3_600)];
    assert_eq!(plan(&i).route, Route::SenderQueue);

    i.guardians = vec![guardian("Office", true, 4_000, 3_600)];
    assert_eq!(
        plan(&i).route,
        Route::Guardian("Office".to_owned()),
        "exactly enough fits"
    );
}

#[test]
fn iphone_prefers_the_mailbox_to_its_queue() {
    for kind in [SenderKind::IosApp, SenderKind::IosExtension] {
        let mut i = input();
        i.sender.kind = kind;
        i.relay.mailbox = true;
        i.relay.mailbox_max = 4_000;
        let p = plan(&i);
        assert_eq!(p.route, Route::ServerMailbox);
        assert_eq!(p.arrival, Arrival::WhenOpensApp);
        assert_eq!(p.duty, Duty::Nothing);
        assert_eq!(p.deadline, Some(1_000 + 24 * 60 * 60));
        assert_eq!(p.blocked, None);
    }

    let mut i = input();
    i.relay.mailbox = true;
    i.relay.mailbox_max = 4_000;
    assert_eq!(
        plan(&i).route,
        Route::SenderQueue,
        "a PC sending to an off PC keeps its own queue"
    );

    for kind in [SenderKind::Desktop, SenderKind::Android] {
        for target in [TargetKind::Android, TargetKind::Ios] {
            let mut i = input();
            i.sender.kind = kind.clone();
            i.recipient.kind = target;
            i.relay.mailbox = true;
            i.relay.mailbox_max = 4_000;
            assert_eq!(plan(&i).route, Route::ServerMailbox);
        }
    }

    let mut i = input();
    i.sender.kind = SenderKind::IosApp;
    i.relay.mailbox = true;
    i.relay.mailbox_max = 4_000;
    i.guardians = vec![guardian("Office", true, 4_000, 3_600)];
    assert_eq!(
        plan(&i).route,
        Route::Guardian("Office".to_owned()),
        "the guardian comes before the mailbox"
    );
}

#[test]
fn mailbox_is_never_used_when_the_relay_has_none() {
    let mut i = input();
    i.sender.kind = SenderKind::IosApp;
    i.relay.mailbox = false;
    i.relay.mailbox_max = 4_000;
    assert_eq!(plan(&i).route, Route::SenderQueue);

    i.relay.mailbox = true;
    i.relay.mailbox_max = 3_999;
    assert_eq!(
        plan(&i).route,
        Route::SenderQueue,
        "too big for the mailbox"
    );
}

#[test]
fn guardian_deadline_is_at_most_seven_days() {
    let mut i = input();
    i.guardians = vec![guardian("Office", true, 4_000, MAX_WAIT * 3)];
    assert_eq!(plan(&i).deadline, Some(1_000 + MAX_WAIT));

    i.guardians = vec![guardian("Office", true, 4_000, 60)];
    assert_eq!(plan(&i).deadline, Some(1_060));
}
