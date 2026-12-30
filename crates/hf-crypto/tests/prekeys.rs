//! The prekeys of one device (wire.md §3.2): one every 7 days, private keys kept 14 days, and the wait a
//! sender may use with a prekey taken from a card (§4.6 step 6).

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use hf_crypto::prekeys::Prekeys;
use hf_proto::limits::MAX_WAIT;

const NOW: u64 = 1_797_120_000;
const DAY: u64 = 24 * 3600;

#[test]
fn a_device_creates_a_prekey_every_seven_days() {
    let mut p = Prekeys::new(NOW);
    assert_eq!(p.current(), Some(NOW));
    assert_eq!(p.rotate(NOW + 7 * DAY - 1), None);
    assert_eq!(p.current(), Some(NOW));
    assert_eq!(p.rotate(NOW + 7 * DAY), Some(NOW + 7 * DAY));
    assert_eq!(p.current(), Some(NOW + 7 * DAY));
}

#[test]
fn each_rotation_has_its_own_created_time() {
    let mut p = Prekeys::new(NOW);
    assert_eq!(p.rotate(NOW + 7 * DAY), Some(NOW + 7 * DAY));
    assert_eq!(p.rotate(NOW + 7 * DAY), None, "not due again");
    assert_eq!(p.rotate(NOW + 6 * DAY), None, "no clock travel backwards");
    assert_eq!(p.rotate(NOW + 14 * DAY), Some(NOW + 14 * DAY));
}

#[test]
fn a_private_key_is_deleted_at_fourteen_days_and_not_before() {
    let mut p = Prekeys::new(NOW);
    assert_eq!(p.rotate(NOW + 7 * DAY), Some(NOW + 7 * DAY));
    assert!(p.delete_expired(NOW + 14 * DAY - 1).is_empty());
    assert_eq!(p.delete_expired(NOW + 14 * DAY), [NOW]);
    assert_eq!(p.current(), Some(NOW + 7 * DAY));
    assert_eq!(p.delete_expired(NOW + 14 * DAY), [], "not twice");
    assert_eq!(p.delete_expired(NOW + 21 * DAY), [NOW + 7 * DAY]);
}

#[test]
fn a_sender_may_wait_the_whole_week_only_while_the_prekey_is_young() {
    // Fresh, and exactly 7 days old: the age plus the 7-day wait is at most 14 days.
    assert_eq!(Prekeys::for_sender(NOW, NOW, MAX_WAIT), Some(MAX_WAIT));
    assert_eq!(
        Prekeys::for_sender(NOW + 7 * DAY, NOW, MAX_WAIT),
        Some(MAX_WAIT)
    );
    // One second later only what is left before the prekey's 14th day, as `plan.m1` says.
    assert_eq!(
        Prekeys::for_sender(NOW + 7 * DAY + 1, NOW, MAX_WAIT),
        Some(7 * DAY - 1)
    );
    // A shorter wait that still fits is kept as it is.
    assert_eq!(Prekeys::for_sender(NOW + 13 * DAY, NOW, DAY), Some(DAY));
    // At 14 days there is nothing to wait: the sender needs a fresh card (a guardian PC keeps one) and a
    // delivery to the deleted prekey is answered with `resend-request`.
    assert_eq!(Prekeys::for_sender(NOW + 14 * DAY, NOW, MAX_WAIT), None);
    // A prekey from the future (up to 48 h are accepted) takes the full wait.
    assert_eq!(
        Prekeys::for_sender(NOW, NOW + DAY, MAX_WAIT),
        Some(MAX_WAIT)
    );
}
