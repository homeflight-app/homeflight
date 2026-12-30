//! Tests of the types and limits of `plan()`.

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use hf_delivery::{
    Arrival, Block, Duty, GuardianState, MAX_WAIT, PREKEY_LIFE, Plan, PlanInput, Presence,
    Recipient, RelayCaps, Route, SenderContext, SenderKind, TOO_BIG, TargetKind,
};

fn input() -> PlanInput {
    PlanInput {
        sender: SenderContext {
            kind: SenderKind::Desktop,
            now: 1_000,
        },
        recipient: Recipient {
            kind: TargetKind::Ios,
            person: true,
            background: false,
            wake: true,
            nse_budget: 8 * 1024 * 1024,
            name: "Ana".to_owned(),
        },
        presence: Presence::Asleep,
        wake_token_expires: Some(2_000),
        guardians: vec![GuardianState {
            name: "Office".to_owned(),
            online: true,
            max_bytes: 10 * 1024 * 1024 * 1024,
            max_hold: MAX_WAIT,
            receivers: true,
        }],
        relay: RelayCaps {
            mailbox: true,
            mailbox_max: 1024,
            quota_left: Some(2_000),
            quota_resets: 3_000,
        },
        prekey_created: 500,
        total_bytes: 4_000,
        first_time_with_person: true,
        direct_likely: Some(true),
        revoked: false,
        kind_supported: true,
    }
}

fn plan() -> Plan {
    Plan {
        route: Route::Guardian("Office".to_owned()),
        arrival: Arrival::WhenTapped,
        duty: Duty::Nothing,
        deadline: Some(2_000),
        needs_accept: true,
        blocked: Some(Block::QuotaToday(3_000)),
    }
}

#[test]
fn types_are_plain_data() {
    assert_eq!(input(), input().clone());
    assert_eq!(plan(), plan().clone());
    assert_eq!(SenderKind::IosExtension, SenderKind::IosExtension.clone());
    assert_eq!(TargetKind::Android, TargetKind::Android.clone());
    assert_eq!(Presence::Online, Presence::Online.clone());
    assert_eq!(Arrival::NeedsBothOpen, Arrival::NeedsBothOpen.clone());
    assert_eq!(Duty::KeepAppOpen, Duty::KeepAppOpen.clone());
    assert_ne!(
        Route::SenderQueue,
        Route::Guardian("Office".to_owned()),
        "guardian route carries its name"
    );
}

#[test]
fn constants_are_the_documented_limits() {
    assert_eq!(MAX_WAIT, 7 * 24 * 60 * 60);
    assert_eq!(PREKEY_LIFE, 14 * 24 * 60 * 60);
    assert_eq!(TOO_BIG, 256 * 1024 * 1024 * 1024);
}
