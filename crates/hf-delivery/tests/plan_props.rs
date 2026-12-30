//! Property tests of the promises of `plan()`.

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use hf_delivery::plan::plan;
use hf_delivery::{
    Arrival, Duty, GuardianState, PREKEY_LIFE, PlanInput, Presence, Recipient, RelayCaps, Route,
    SenderContext, SenderKind, TOO_BIG, TargetKind,
};
use proptest::prelude::*;

const DAY: u64 = 24 * 60 * 60;
const GIB: u64 = 1024 * 1024 * 1024;
const MAX_SIZE: u64 = 300 * GIB;
const BASE_NOW: u64 = 1_800_000_000;
const SPAN: u64 = 20 * DAY;

/// Sizes from 0 to 300 GiB, with the edges around the manifest limit.
fn size() -> impl Strategy<Value = u64> {
    prop_oneof![
        Just(0u64),
        Just(TOO_BIG - 1),
        Just(TOO_BIG),
        Just(TOO_BIG + 1),
        Just(MAX_SIZE),
        0u64..=MAX_SIZE,
    ]
}

fn sender_kind() -> impl Strategy<Value = SenderKind> {
    prop_oneof![
        Just(SenderKind::Desktop),
        Just(SenderKind::Android),
        Just(SenderKind::IosApp),
        Just(SenderKind::IosExtension),
    ]
}

fn target_kind() -> impl Strategy<Value = TargetKind> {
    prop_oneof![
        Just(TargetKind::Desktop),
        Just(TargetKind::Android),
        Just(TargetKind::Ios),
    ]
}

fn presence() -> impl Strategy<Value = Presence> {
    prop_oneof![
        Just(Presence::Online),
        Just(Presence::Asleep),
        Just(Presence::Offline),
        Just(Presence::Unknown),
    ]
}

fn guardian() -> impl Strategy<Value = GuardianState> {
    (
        "[a-z ]{1,12}",
        any::<bool>(),
        size(),
        prop_oneof![Just(0u64), Just(MAX_SIZE), 0u64..=SPAN],
        any::<bool>(),
    )
        .prop_map(
            |(name, online, max_bytes, max_hold, receivers)| GuardianState {
                name,
                online,
                max_bytes,
                max_hold,
                receivers,
            },
        )
}

fn recipient() -> impl Strategy<Value = Recipient> {
    (
        target_kind(),
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
        size(),
        "[a-z ]{1,12}",
    )
        .prop_map(
            |(kind, person, background, wake, nse_budget, name)| Recipient {
                kind,
                person,
                background,
                wake,
                nse_budget,
                name,
            },
        )
}

fn relay(now: u64) -> impl Strategy<Value = RelayCaps> {
    (
        any::<bool>(),
        size(),
        prop_oneof![Just(None), (0u64..=MAX_SIZE).prop_map(Some)],
        now..=now + DAY,
    )
        .prop_map(
            |(mailbox, mailbox_max, quota_left, quota_resets)| RelayCaps {
                mailbox,
                mailbox_max,
                quota_left,
                quota_resets,
            },
        )
}

/// Any `PlanInput`: every enum value, sizes from 0 to 300 GiB, times around `now`
/// and 0 to 3 guardians.
fn plan_input() -> impl Strategy<Value = PlanInput> {
    (BASE_NOW - SPAN..=BASE_NOW + SPAN).prop_flat_map(|now| {
        let wake_token = prop_oneof![
            Just(None),
            Just(Some(now)),
            Just(Some(now.saturating_sub(1))),
            (now.saturating_sub(2 * DAY)..=now + 2 * DAY).prop_map(Some),
        ];
        let prekey = prop_oneof![
            Just(now.saturating_sub(PREKEY_LIFE - 1)),
            Just(now.saturating_sub(PREKEY_LIFE)),
            Just(now.saturating_sub(PREKEY_LIFE + 1)),
            Just(now.saturating_sub(15 * DAY)),
            now.saturating_sub(SPAN)..=now,
        ];
        let sender = (sender_kind(), Just(now)).prop_map(|(kind, now)| SenderContext { kind, now });
        let guardians = prop::collection::vec(guardian(), 0..=3);
        (
            sender,
            recipient(),
            presence(),
            wake_token,
            guardians,
            relay(now),
            prekey,
            size(),
            any::<bool>(),
            any::<Option<bool>>(),
            any::<bool>(),
            any::<bool>(),
        )
            .prop_map(
                |(
                    sender,
                    recipient,
                    presence,
                    wake_token_expires,
                    guardians,
                    relay,
                    prekey_created,
                    total_bytes,
                    first_time_with_person,
                    direct_likely,
                    revoked,
                    kind_supported,
                )| PlanInput {
                    sender,
                    recipient,
                    presence,
                    wake_token_expires,
                    guardians,
                    relay,
                    prekey_created,
                    total_bytes,
                    first_time_with_person,
                    direct_likely,
                    revoked,
                    kind_supported,
                },
            )
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn now_only_when_online(input in plan_input()) {
        let p = plan(&input);
        if p.arrival == Arrival::Now {
            prop_assert_eq!(input.presence, Presence::Online);
        }
    }

    #[test]
    fn an_iphone_that_keeps_the_send_has_a_duty(input in plan_input()) {
        let p = plan(&input);
        let ios = matches!(input.sender.kind, SenderKind::IosApp | SenderKind::IosExtension);
        let keeps = matches!(p.route, Route::SenderQueue | Route::TwoTaps);
        // A blocked send is not kept by the sender.
        if ios && keeps && p.blocked.is_none() {
            prop_assert_ne!(p.duty, Duty::Nothing);
        }
    }

    #[test]
    fn deadline_never_passes_the_prekey(input in plan_input()) {
        let p = plan(&input);
        let limit = input.prekey_created.saturating_add(PREKEY_LIFE);
        if let Some(deadline) = p.deadline {
            // `plan()` pins a deadline at `now` when the prekey had already expired.
            prop_assert!(deadline <= limit || deadline == input.sender.now);
        } else {
            prop_assert_eq!(p.route, Route::Live);
            prop_assert!(matches!(p.arrival, Arrival::Now | Arrival::Unknown));
        }
    }

    #[test]
    fn plan_never_panics(input in plan_input()) {
        let p = plan(&input);
        prop_assert_eq!(p, plan(&input));
    }

    #[test]
    fn a_blocked_plan_is_never_now(input in plan_input()) {
        let p = plan(&input);
        if p.blocked.is_some() {
            prop_assert_ne!(p.arrival, Arrival::Now);
        }
    }
}
