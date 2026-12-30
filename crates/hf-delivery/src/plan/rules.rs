//! The rules of `plan()`, in the order they are tried.

use super::types::{
    Arrival, Block, Duty, Plan, PlanInput, Presence, Route, SenderKind, TargetKind,
};
use super::{MAILBOX_HOLD, MAX_WAIT, PREKEY_LIFE, TOO_BIG};

/// The plan a rule makes; `needs_accept` is the same in every plan.
fn make(
    input: &PlanInput,
    route: Route,
    arrival: Arrival,
    duty: Duty,
    blocked: Option<Block>,
) -> Plan {
    Plan {
        route,
        arrival,
        duty,
        deadline: None,
        needs_accept: input.recipient.person && input.first_time_with_person,
        blocked,
    }
}

/// The prekey age rule: no wait outlives the prekey. Routes that go now
/// have no deadline; every other plan waits at most until the prekey's 14th day.
pub(super) fn wait_limit(input: &PlanInput, mut plan: Plan) -> Plan {
    if plan.route == Route::Live && plan.arrival != Arrival::InSeconds {
        return plan;
    }
    let limit = input.prekey_created.saturating_add(PREKEY_LIFE);
    plan.deadline = Some(if limit <= input.sender.now {
        input.sender.now
    } else {
        plan.deadline
            .unwrap_or(input.sender.now.saturating_add(MAX_WAIT))
            .min(limit)
    });
    plan
}

/// The send cannot go ahead: revoked, an app that cannot receive it, or too big.
pub(super) fn blocked(input: &PlanInput) -> Option<Plan> {
    let block = if input.revoked {
        Block::Revoked
    } else if !input.kind_supported {
        Block::UpdateNeeded
    } else if input.total_bytes > TOO_BIG {
        Block::TooBig
    } else {
        return None;
    };
    Some(make(
        input,
        Route::SenderQueue,
        Arrival::WhenOpensApp,
        Duty::Nothing,
        Some(block),
    ))
}

/// The destination is connected: live and now. A send larger than the daily quota left is blocked until
/// the quota resets only when it is known that there is no direct path: it waits in the sender's queue. While
/// that is not known, nothing is promised.
pub(super) fn live(input: &PlanInput) -> Option<Plan> {
    if !matches!(input.presence, Presence::Online) {
        return None;
    }
    let over = matches!(input.relay.quota_left, Some(left) if left < input.total_bytes);
    let arrival = match input.direct_likely {
        Some(false) if over => {
            let mut plan = queue(input);
            plan.blocked = Some(Block::QuotaToday(input.relay.quota_resets));
            return Some(plan);
        }
        None if over => Arrival::Unknown,
        _ => Arrival::Now,
    };
    Some(make(input, Route::Live, arrival, Duty::Nothing, None))
}

/// Whether the sender holds a wake token that has not expired.
fn valid_wake_token(input: &PlanInput) -> bool {
    matches!(input.wake_token_expires, Some(t) if t > input.sender.now)
}

/// Whether the recipient is a sleeping phone that can be woken.
fn asleep_wakeable(input: &PlanInput) -> bool {
    matches!(input.presence, Presence::Asleep) && input.recipient.wake && valid_wake_token(input)
}

/// The arrival a guardian to a phone target promises.
fn phone_arrival(input: &PlanInput) -> Arrival {
    let large_iphone = asleep_wakeable(input) && matches!(input.recipient.kind, TargetKind::Ios);
    if large_iphone && input.total_bytes > input.recipient.nse_budget {
        Arrival::WhenTapped
    } else {
        Arrival::WhenOpensApp
    }
}

/// The first of guardian, server mailbox, two taps and the sender's queue, with the given
/// arrival for all but two taps.
fn phone_fallback(input: &PlanInput, arrival: Arrival) -> Plan {
    if let Some(mut plan) = guardian(input).or_else(|| mailbox(input)) {
        plan.arrival = arrival;
        return plan;
    }
    if let Some(plan) = two_taps(input) {
        return plan;
    }
    let mut plan = queue(input);
    plan.arrival = arrival;
    plan
}

/// A sleeping phone is woken with a notification when it can be woken.
pub(super) fn asleep(input: &PlanInput) -> Option<Plan> {
    if !asleep_wakeable(input) {
        return None;
    }
    match input.recipient.kind {
        TargetKind::Android if input.recipient.background => Some(make(
            input,
            Route::Live,
            Arrival::InSeconds,
            Duty::Nothing,
            None,
        )),
        TargetKind::Ios if input.total_bytes <= input.recipient.nse_budget => Some(make(
            input,
            Route::NseSmall,
            Arrival::InSeconds,
            Duty::Nothing,
            None,
        )),
        TargetKind::Ios => Some(phone_fallback(input, Arrival::WhenTapped)),
        _ => None,
    }
}

/// A phone that cannot be woken waits until someone opens the app.
pub(super) fn phone_unwakeable(input: &PlanInput) -> Option<Plan> {
    let phone = matches!(input.recipient.kind, TargetKind::Android | TargetKind::Ios);
    let off = matches!(
        input.presence,
        Presence::Asleep | Presence::Offline | Presence::Unknown
    );
    let can_wake = input.recipient.wake && valid_wake_token(input);
    if !phone || !off || can_wake {
        return None;
    }
    Some(phone_fallback(input, Arrival::WhenOpensApp))
}

/// The recipient is off and an online guardian can hold the send until the recipient
/// turns back on.
pub(super) fn guardian(input: &PlanInput) -> Option<Plan> {
    if matches!(input.presence, Presence::Online) {
        return None;
    }
    let guardian = input
        .guardians
        .iter()
        .find(|g| g.online && g.max_bytes >= input.total_bytes)?;
    let arrival = match input.recipient.kind {
        TargetKind::Desktop => Arrival::WhenDeviceOn,
        TargetKind::Android | TargetKind::Ios => phone_arrival(input),
    };
    let mut plan = make(
        input,
        Route::Guardian(guardian.name.clone()),
        arrival,
        Duty::Nothing,
        None,
    );
    plan.deadline = Some(input.sender.now + guardian.max_hold.min(MAX_WAIT));
    Some(plan)
}

/// The relay's server mailbox holds the send for a day when it is enabled and fits.
pub(super) fn mailbox(input: &PlanInput) -> Option<Plan> {
    if !input.relay.mailbox || input.total_bytes > input.relay.mailbox_max {
        return None;
    }
    let phone = matches!(input.recipient.kind, TargetKind::Android | TargetKind::Ios);
    let uses_mailbox = match input.sender.kind {
        SenderKind::IosApp | SenderKind::IosExtension => true,
        SenderKind::Desktop | SenderKind::Android => phone,
    };
    if !uses_mailbox {
        return None;
    }
    let mut plan = make(
        input,
        Route::ServerMailbox,
        Arrival::WhenOpensApp,
        Duty::Nothing,
        None,
    );
    plan.deadline = Some(input.sender.now + MAILBOX_HOLD);
    Some(plan)
}

/// An iPhone with nowhere to store a send to a phone asks both people to tap; a computer needs nobody.
pub(super) fn two_taps(input: &PlanInput) -> Option<Plan> {
    let ios_sender = matches!(
        input.sender.kind,
        SenderKind::IosApp | SenderKind::IosExtension
    );
    let desktop = matches!(input.recipient.kind, TargetKind::Desktop);
    if !ios_sender || desktop || input.recipient.background {
        return None;
    }
    if guardian(input).is_some() || mailbox(input).is_some() {
        return None;
    }
    Some(make(
        input,
        Route::TwoTaps,
        Arrival::TwoTaps,
        Duty::TapWhenNotified,
        None,
    ))
}

/// The fallback: the send waits in the sender's queue.
pub(super) fn queue(input: &PlanInput) -> Plan {
    match input.sender.kind {
        SenderKind::Desktop | SenderKind::Android => make(
            input,
            Route::SenderQueue,
            Arrival::WhenDeviceOn,
            Duty::KeepThisDeviceOn,
            None,
        ),
        SenderKind::IosApp | SenderKind::IosExtension => make(
            input,
            Route::SenderQueue,
            Arrival::WhenOpensApp,
            Duty::TapWhenNotified,
            None,
        ),
    }
}
