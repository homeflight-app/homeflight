//! Tests of the phrases of the forecast and of each send state.

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use hf_delivery::plan::plan;
use hf_delivery::{
    Arrival, FailReason, GuardianState, PREKEY_LIFE, PlanInput, Presence, Recipient, RelayCaps,
    Route, SendState, SenderContext, SenderKind, TOO_BIG, TargetKind, WaitReason, forecast,
    state_phrase,
};
use proptest::prelude::*;

const DAY: u64 = 24 * 60 * 60;
const GIB: u64 = 1024 * 1024 * 1024;
const MAX_SIZE: u64 = 300 * GIB;
const BASE_NOW: u64 = 1_800_000_000;
const SPAN: u64 = 20 * DAY;

const PLAN_KEYS: [&str; 19] = [
    "plan.now",
    "plan.seconds",
    "plan.seconds_notification",
    "plan.when_tapped",
    "plan.when_opens",
    "plan.held_by_guardian",
    "plan.held_by_their_pc",
    "plan.off_sent_when_on",
    "plan.off_notify_you",
    "plan.mailbox_24h",
    "plan.two_taps",
    "plan.blocked_update",
    "plan.blocked_revoked",
    "plan.too_big",
    "plan.quota_today",
    "plan.keep_on",
    "plan.leave_internet",
    "plan.deadline",
    "plan.needs_accept",
];

const STATE_KEYS: [&str; 19] = [
    "state.preparing.one",
    "state.preparing.other",
    "state.sending",
    "state.held_by",
    "state.waiting_tap",
    "state.waiting_on",
    "state.waiting_accept",
    "state.waiting_opens",
    "state.waiting_quota",
    "state.waiting_confirmation",
    "state.needs_you",
    "state.retrying",
    "state.delivered",
    "state.declined",
    "state.failed_damaged",
    "state.failed_space",
    "state.failed",
    "state.expired",
    "state.cancelled",
];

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

/// Any `PlanInput`, copied from `plan_props.rs`: every enum value, sizes from 0 to 300 GiB,
/// times around `now` and 0 to 3 guardians.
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
            name: "Ana".to_owned(),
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

fn keys(phrases: &[hf_delivery::Phrase]) -> Vec<&'static str> {
    phrases.iter().map(|phrase| phrase.key).collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn every_plan_has_a_main_phrase_unless_nothing_is_known(input in plan_input()) {
        let p = plan(&input);
        let phrases = forecast(&p, &input);
        let said = phrases.iter().any(|phrase| phrase.key != "plan.needs_accept");
        prop_assert_eq!(said, p.arrival != Arrival::Unknown);
        prop_assert!(phrases.iter().all(|phrase| PLAN_KEYS.contains(&phrase.key)));
    }
}

#[test]
fn every_key_exists_in_en_and_es() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../i18n/");
    for file in ["en.json", "es.json"] {
        let text = std::fs::read_to_string(format!("{dir}{file}")).unwrap();
        for key in PLAN_KEYS.into_iter().chain(STATE_KEYS) {
            assert!(text.contains(&format!("\"{key}\":")), "{file} lacks {key}");
        }
    }
}

#[test]
fn iphone_asleep_small_says_notification_never_now() {
    let mut i = input();
    i.recipient.kind = TargetKind::Ios;
    i.presence = Presence::Asleep;
    i.total_bytes = i.recipient.nse_budget;
    let p = plan(&i);
    assert_eq!(p.route, Route::NseSmall);
    assert_eq!(p.arrival, Arrival::InSeconds);

    let phrases = forecast(&p, &i);
    let main = &phrases[0];
    assert_eq!(main.key, "plan.seconds_notification");
    assert_ne!(main.key, "plan.now");
    assert!(main.params.is_empty());
}

#[test]
fn delivered_carries_the_time() {
    let phrase = state_phrase(&SendState::Delivered(1_800_000_000), "Ana", 3);
    assert_eq!(phrase.key, "state.delivered");
    assert_eq!(phrase.params, vec![("time", "1800000000".to_owned())]);
}

#[test]
fn first_time_and_shortened_prekey_are_added() {
    let mut i = input();
    i.recipient.person = true;
    i.first_time_with_person = true;
    i.prekey_created = i.sender.now - 10 * DAY;
    let phrases = forecast(&plan(&i), &i);
    assert_eq!(
        keys(&phrases),
        [
            "plan.off_sent_when_on",
            "plan.leave_internet",
            "plan.deadline",
            "plan.needs_accept",
        ]
    );
    let deadline = &phrases[2];
    assert!(deadline.params.contains(&("name", "Ana".to_owned())));
    assert!(
        deadline
            .params
            .contains(&("date", (i.sender.now + 4 * DAY).to_string()))
    );
}

#[test]
fn a_blocked_plan_shows_only_its_block_phrase() {
    let mut i = input();
    i.revoked = true;
    i.recipient.person = true;
    i.first_time_with_person = true;
    let phrases = forecast(&plan(&i), &i);
    assert_eq!(keys(&phrases), ["plan.blocked_revoked"]);
    assert!(phrases[0].params.contains(&("name", "Ana".to_owned())));

    i.revoked = false;
    i.total_bytes = TOO_BIG + 1;
    assert_eq!(keys(&forecast(&plan(&i), &i)), ["plan.too_big"]);

    i.total_bytes = 4_000;
    i.presence = Presence::Online;
    i.direct_likely = Some(false);
    i.relay.quota_left = Some(1_000);
    assert_eq!(keys(&forecast(&plan(&i), &i)), ["plan.quota_today"]);
    i.direct_likely = None;
    i.first_time_with_person = false;
    let phrases = forecast(&plan(&i), &i);
    assert!(phrases.is_empty(), "neither the limit nor now: {phrases:?}");
}

#[test]
fn preparing_uses_the_singular_only_for_one() {
    let one = state_phrase(&SendState::Preparing, "Ana", 1);
    assert_eq!(one.key, "state.preparing.one");
    assert!(one.params.is_empty());

    let three = state_phrase(&SendState::Preparing, "Ana", 3);
    assert_eq!(three.key, "state.preparing.other");
    assert!(three.params.contains(&("count", "3".to_owned())));
}

#[test]
fn every_state_has_its_key() {
    use SendState as S;
    use WaitReason as W;

    fn check(state: &SendState, key: &str) {
        let phrase = state_phrase(state, "Ana", 3);
        assert_eq!(phrase.key, key);
        assert!(STATE_KEYS.contains(&phrase.key));
    }
    check(&S::Preparing, "state.preparing.other");
    check(&S::Sending(40), "state.sending");
    check(&S::HeldBy("Office".to_owned()), "state.held_by");
    check(&S::Waiting(W::Tap), "state.waiting_tap");
    check(&S::Waiting(W::DeviceOn), "state.waiting_on");
    check(&S::Waiting(W::Accept), "state.waiting_accept");
    check(&S::Waiting(W::OpensApp), "state.waiting_opens");
    check(&S::Waiting(W::QuotaToday(2_000)), "state.waiting_quota");
    check(&S::Waiting(W::Confirmation), "state.waiting_confirmation");
    check(&S::NeedsYou, "state.needs_you");
    check(&S::Retrying, "state.retrying");
    check(&S::Delivered(1_000), "state.delivered");
    check(&S::Declined(1_000), "state.declined");
    check(
        &S::Failed(FailReason::Damaged, 1_000),
        "state.failed_damaged",
    );
    check(&S::Failed(FailReason::NoSpace, 1_000), "state.failed_space");
    check(&S::Failed(FailReason::Other, 1_000), "state.failed");
    check(&S::Expired(1_000), "state.expired");
    check(&S::Cancelled(1_000), "state.cancelled");
}
