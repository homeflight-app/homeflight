//! `TokenPolicy`: the 60-second start-up comparison (§3.5 rule 6, R13), wake token lifetimes and the
//! push-registration window (§11.2).

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use hf_identity::{STARTUP_COMPARE, TokenPolicy};

const NOW: u64 = 1_800_000_000;
const DAY: u64 = 24 * 3600;

#[test]
fn a_desktop_waits_60_seconds_or_for_the_answers_after_start_and_reconnection() {
    let mut p = TokenPolicy::desktop(NOW);
    assert!(!p.may_use(NOW, true));
    assert!(!p.may_use(NOW + STARTUP_COMPARE - 1, true));
    assert!(p.may_use(NOW + STARTUP_COMPARE, true));

    p.reconnected(NOW + 100);
    assert!(!p.may_use(NOW + 101, true));
    p.compared(NOW + 102);
    assert!(p.may_use(NOW + 102, true));
    assert!(TokenPolicy::phone().may_use(NOW, true));
}

#[test]
fn a_tombstoned_relation_is_never_served() {
    let p = TokenPolicy::phone();
    assert!(!p.may_use(NOW, false));
    assert_eq!(p.wake_token_expires(NOW, false), None);
}

#[test]
fn wake_tokens_last_a_day_and_self_tokens_the_watch() {
    let phone = TokenPolicy::phone();
    assert_eq!(phone.wake_token_expires(NOW, true), Some(NOW + DAY));
    assert_eq!(
        phone.self_token_expires(NOW, NOW + 3 * DAY),
        Some(NOW + 3 * DAY)
    );
    assert_eq!(
        phone.self_token_expires(NOW, NOW + 30 * DAY),
        Some(NOW + 7 * DAY)
    );
    assert_eq!(
        TokenPolicy::desktop(0).self_token_expires(NOW, NOW + DAY),
        None
    );
}

#[test]
fn self_tokens_are_not_minted_for_a_watch_that_already_ended() {
    let phone = TokenPolicy::phone();
    assert_eq!(phone.self_token_expires(NOW, NOW - 1), None);
    assert_eq!(phone.self_token_expires(NOW, NOW), None);
    assert_eq!(phone.self_token_expires(NOW, NOW + 1), Some(NOW + 1));
}

#[test]
fn a_desktop_mints_only_with_an_unexpired_push_registration_of_at_most_7_days() {
    let mut p = TokenPolicy::desktop(0);
    assert_eq!(p.wake_token_expires(NOW, true), None);

    assert!(p.push_registration(NOW, NOW, NOW + 30 * DAY));
    assert_eq!(p.wake_token_expires(NOW, true), Some(NOW + DAY));
    assert_eq!(
        p.wake_token_expires(NOW + 7 * DAY - 1, true),
        Some(NOW + 8 * DAY - 1)
    );
    assert_eq!(
        p.wake_token_expires(NOW + 7 * DAY, true),
        None,
        "clamped to 7 days"
    );

    // Only a newer `issued` replaces it.
    assert!(!p.push_registration(NOW, NOW, NOW + 9 * DAY));
    assert!(!p.push_registration(NOW, NOW - 1, NOW + 9 * DAY));
    assert!(p.push_registration(NOW + 7 * DAY, NOW + 7 * DAY, NOW + 8 * DAY));
    assert!(p.wake_token_expires(NOW + 7 * DAY, true).is_some());
}

#[test]
fn a_registration_issued_far_in_the_future_is_refused_and_blocks_nothing() {
    // 48 h of clock skew are accepted; a second more is refused.
    let mut p = TokenPolicy::desktop(0);
    assert!(p.push_registration(NOW, NOW + 48 * 3600, NOW + 10 * DAY));
    let mut p = TokenPolicy::desktop(0);
    assert!(!p.push_registration(NOW, NOW + 48 * 3600 + 1, NOW + 10 * DAY));
    assert_eq!(p.wake_token_expires(NOW, true), None);

    // The refused future registration does not block a later real one.
    assert!(p.push_registration(NOW, NOW, NOW + DAY));
    assert_eq!(p.wake_token_expires(NOW, true), Some(NOW + DAY));
}
