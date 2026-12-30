//! The phrases the sender reads before sending: the forecast as keys into `i18n/`.

use crate::plan::{Arrival, Block, Duty, Plan, PlanInput, Route, TargetKind, shortened};

/// A sentence to show, as an `i18n` key and its parameters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Phrase {
    /// The key in `i18n/*.json`.
    pub key: &'static str,
    /// Placeholder names and their values.
    pub params: Vec<(&'static str, String)>,
}

/// A phrase with no parameters.
pub(crate) fn simple(key: &'static str) -> Phrase {
    Phrase {
        key,
        params: Vec::new(),
    }
}

/// A phrase whose only parameter is the recipient's name.
pub(crate) fn named(key: &'static str, name: &str) -> Phrase {
    Phrase {
        key,
        params: vec![("name", name.to_owned())],
    }
}

/// The phrases to show before touching: the main phrase, unless nothing can be said yet, and the added ones,
/// in order.
#[must_use]
pub fn forecast(plan: &Plan, input: &PlanInput) -> Vec<Phrase> {
    let name = input.recipient.name.as_str();
    let mut phrases = Vec::from_iter(main_phrase(plan, input, name));
    phrases.extend(extras(plan, input, name));
    phrases
}

/// The phrase this plan falls in.
fn main_phrase(plan: &Plan, input: &PlanInput, name: &str) -> Option<Phrase> {
    if let Some(block) = &plan.blocked {
        return Some(blocked_phrase(block, name));
    }
    if receivers_holds(plan, input) {
        return Some(named("plan.held_by_their_pc", name));
    }
    Some(match plan.arrival {
        Arrival::Unknown => return None,
        Arrival::Now => simple("plan.now"),
        Arrival::InSeconds if matches!(plan.route, Route::NseSmall) => {
            simple("plan.seconds_notification")
        }
        Arrival::InSeconds => simple("plan.seconds"),
        Arrival::WhenTapped => named("plan.when_tapped", name),
        Arrival::TwoTaps | Arrival::NeedsBothOpen => named("plan.two_taps", name),
        Arrival::WhenOpensApp => when_opens(plan, input, name),
        Arrival::WhenDeviceOn => when_device_on(plan),
    })
}

/// Whether the guardian the plan chose, the first that can take the send, is the recipient's.
fn receivers_holds(plan: &Plan, input: &PlanInput) -> bool {
    let mut able = input
        .guardians
        .iter()
        .filter(|g| g.online && g.max_bytes >= input.total_bytes);
    matches!(plan.route, Route::Guardian(_)) && able.next().is_some_and(|g| g.receivers)
}

/// A plan that waits for the recipient to open the app.
fn when_opens(plan: &Plan, input: &PlanInput, name: &str) -> Phrase {
    match &plan.route {
        Route::ServerMailbox => named("plan.mailbox_24h", name),
        Route::SenderQueue if matches!(input.recipient.kind, TargetKind::Desktop) => {
            simple("plan.off_notify_you")
        }
        _ => named("plan.when_opens", name),
    }
}

/// A plan that waits for a device to turn on.
fn when_device_on(plan: &Plan) -> Phrase {
    match &plan.route {
        Route::Guardian(guardian) => Phrase {
            key: "plan.held_by_guardian",
            params: vec![("guardian", guardian.clone())],
        },
        _ => simple("plan.off_sent_when_on"),
    }
}

/// The phrase of a blocked plan.
fn blocked_phrase(block: &Block, name: &str) -> Phrase {
    match block {
        Block::Revoked => named("plan.blocked_revoked", name),
        Block::UpdateNeeded => named("plan.blocked_update", name),
        Block::TooBig => simple("plan.too_big"),
        Block::QuotaToday(_) => simple("plan.quota_today"),
    }
}

/// What the sender needs to do, or know, besides the main phrase.
fn extras(plan: &Plan, input: &PlanInput, name: &str) -> Vec<Phrase> {
    if plan.blocked.is_some() {
        return Vec::new();
    }
    let mut out = Vec::new();
    if plan.duty == Duty::KeepThisDeviceOn {
        if matches!(plan.arrival, Arrival::WhenTapped) && matches!(plan.route, Route::SenderQueue) {
            out.push(simple("plan.keep_on"));
        }
        if matches!(plan.arrival, Arrival::WhenDeviceOn) && matches!(plan.route, Route::SenderQueue)
        {
            out.push(simple("plan.leave_internet"));
        }
    }
    if let Some(deadline) = plan.deadline
        && shortened(plan, input.sender.now)
    {
        out.push(Phrase {
            key: "plan.deadline",
            params: vec![("name", name.to_owned()), ("date", deadline.to_string())],
        });
    }
    if plan.needs_accept {
        out.push(named("plan.needs_accept", name));
    }
    out
}
