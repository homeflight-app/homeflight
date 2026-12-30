//! The scheduler of `hf-delivery`: the types of `plan()` and the limits it promises.

mod rules;
mod types;

pub use types::{
    Arrival, Block, Duty, GuardianState, Plan, PlanInput, Presence, Recipient, RelayCaps, Route,
    SenderContext, SenderKind, TargetKind,
};

/// What the sender is promised before touching. The rules are tried in order; the first
/// that returns a plan wins.
#[must_use]
pub fn plan(input: &PlanInput) -> Plan {
    rules::wait_limit(input, chosen(input))
}

/// The plan the first matching rule makes, before the wait is limited by the prekey's age.
fn chosen(input: &PlanInput) -> Plan {
    if let Some(plan) = rules::blocked(input) {
        return plan;
    }
    if let Some(plan) = rules::live(input) {
        return plan;
    }
    if let Some(plan) = rules::asleep(input) {
        return plan;
    }
    if let Some(plan) = rules::phone_unwakeable(input) {
        return plan;
    }
    if let Some(plan) = rules::guardian(input) {
        return plan;
    }
    if let Some(plan) = rules::mailbox(input) {
        return plan;
    }
    if let Some(plan) = rules::two_taps(input) {
        return plan;
    }
    rules::queue(input)
}

/// Whether the plan's wait is shorter than `MAX_WAIT` because of the prekey's age, so the
/// sender has to be told the send may have to be sent again.
#[must_use]
pub fn shortened(plan: &Plan, now: u64) -> bool {
    plan.deadline
        .is_some_and(|deadline| deadline < now.saturating_add(MAX_WAIT))
}

/// Longest a send can wait, in seconds (7 days).
pub const MAX_WAIT: u64 = 7 * 24 * 60 * 60;

/// How long the server mailbox holds a send, in seconds (24 hours).
const MAILBOX_HOLD: u64 = 24 * 60 * 60;

/// Lifetime of a prekey, in seconds (14 days).
pub const PREKEY_LIFE: u64 = 14 * 24 * 60 * 60;

/// Largest manifest, in bytes (256 GiB, wire §4.3).
pub const TOO_BIG: u64 = 256 * 1024 * 1024 * 1024;
