//! The state of each send and the phrase it shows.

use crate::phrase::{Phrase, named, simple};

/// Where a send is now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendState {
    /// Sealing the files, before sending anything.
    Preparing,
    /// Sending, with the percentage delivered.
    Sending(u8),
    /// A device is holding it until the recipient turns on.
    HeldBy(String),
    /// Waiting for one of the reasons of [`WaitReason`].
    Waiting(WaitReason),
    /// The recipient is ready; the sender has to tap to deliver.
    NeedsYou,
    /// Some data arrived badly; retrying.
    Retrying,
    /// Delivered, only with the signed acknowledgement; the time it was delivered.
    Delivered(u64),
    /// Declined by the recipient; when.
    Declined(u64),
    /// Failed for the given reason; when.
    Failed(FailReason, u64),
    /// Expired; when.
    Expired(u64),
    /// Cancelled by the sender; when.
    Cancelled(u64),
}

/// Why a send is waiting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WaitReason {
    /// The recipient has to tap the notification.
    Tap,
    /// The recipient's device has to turn on.
    DeviceOn,
    /// The recipient has to accept the first send.
    Accept,
    /// The recipient has to open the app.
    OpensApp,
    /// Today's quota is used up; it resets at the given time.
    QuotaToday(u64),
    /// Everything went, but the acknowledgement has not come.
    Confirmation,
}

/// Why a send failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FailReason {
    /// Some data arrived damaged.
    Damaged,
    /// The recipient has no space.
    NoSpace,
    /// Any other reason.
    Other,
}

/// The phrase of a state, ready to show.
#[must_use]
pub fn state_phrase(state: &SendState, name: &str, count: u32) -> Phrase {
    match state {
        SendState::Preparing => preparing_phrase(count),
        SendState::Sending(percent) => Phrase {
            key: "state.sending",
            params: vec![("name", name.to_owned()), ("percent", percent.to_string())],
        },
        SendState::HeldBy(guardian) => Phrase {
            key: "state.held_by",
            params: vec![("name", name.to_owned()), ("guardian", guardian.clone())],
        },
        SendState::Waiting(reason) => waiting_phrase(reason, name),
        SendState::NeedsYou => named("state.needs_you", name),
        SendState::Retrying => simple("state.retrying"),
        SendState::Delivered(time) => timed("state.delivered", *time),
        SendState::Declined(time) => timed("state.declined", *time),
        SendState::Failed(reason, time) => failed_phrase(reason, *time),
        SendState::Expired(time) => timed("state.expired", *time),
        SendState::Cancelled(time) => timed("state.cancelled", *time),
    }
}

/// The phrase of `Preparing`: singular for one item, with the count otherwise.
fn preparing_phrase(count: u32) -> Phrase {
    if count == 1 {
        simple("state.preparing.one")
    } else {
        Phrase {
            key: "state.preparing.other",
            params: vec![("count", count.to_string())],
        }
    }
}

/// The phrase of a waiting state.
fn waiting_phrase(reason: &WaitReason, name: &str) -> Phrase {
    match reason {
        WaitReason::Tap => named("state.waiting_tap", name),
        WaitReason::DeviceOn => named("state.waiting_on", name),
        WaitReason::Accept => named("state.waiting_accept", name),
        WaitReason::OpensApp => named("state.waiting_opens", name),
        WaitReason::QuotaToday(reset) => Phrase {
            key: "state.waiting_quota",
            params: vec![("time", reset.to_string())],
        },
        WaitReason::Confirmation => simple("state.waiting_confirmation"),
    }
}

/// The phrase of a failed state.
fn failed_phrase(reason: &FailReason, time: u64) -> Phrase {
    let key = match reason {
        FailReason::Damaged => "state.failed_damaged",
        FailReason::NoSpace => "state.failed_space",
        FailReason::Other => "state.failed",
    };
    timed(key, time)
}

/// A phrase that carries a time, as a Unix time the interface formats.
fn timed(key: &'static str, time: u64) -> Phrase {
    Phrase {
        key,
        params: vec![("time", time.to_string())],
    }
}
