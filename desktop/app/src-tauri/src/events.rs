//! The engine's events as the window reads them: the event `hf`, camelCase JSON as `types.ts` says.

use hf_core::api::{Direction, Event, EventSink, PairFailure, PairingStep, Transfer};
use hf_delivery::{Act, Action, FailReason, SendState, WaitReason};
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter};

/// Emits every event to the window.
pub struct WindowSink(pub AppHandle);

impl EventSink for WindowSink {
    fn on_event(&self, event: Event) {
        #[cfg(any(target_os = "linux", windows))]
        if matches!(event, Event::Destinations) {
            crate::integration::write_menus(&self.0);
        }
        // A window that is gone asks again when it is back.
        let _ = self.0.emit("hf", to_json(&event));
    }
}

/// `event` as the TypeScript `AppEvent`.
#[must_use]
pub fn to_json(event: &Event) -> Value {
    match event {
        Event::Device => json!({ "kind": "device" }),
        Event::Destinations => json!({ "kind": "destinations" }),
        Event::Pairing { id, step } => {
            json!({ "kind": "pairing", "id": id, "step": step_json(step) })
        }
        Event::Transfer(t) => json!({ "kind": "transfer", "transfer": transfer_json(t) }),
        Event::FirstSend {
            id,
            from,
            count,
            bytes,
        } => json!({
            "kind": "firstSend", "id": id, "from": from, "count": count, "bytes": bytes,
        }),
        Event::Act { id, action } => {
            json!({ "kind": "act", "id": id, "action": action_json(*action) })
        }
        Event::History => json!({ "kind": "history" }),
    }
}

pub(crate) fn step_json(step: &PairingStep) -> Value {
    match step {
        PairingStep::ShowLink(link) => json!({ "kind": "showLink", "link": link }),
        PairingStep::ShowCode(code) => json!({ "kind": "showCode", "code": code }),
        PairingStep::Emojis {
            emojis,
            peer_name,
            platform,
            person,
        } => json!({
            "kind": "emojis", "emojis": emojis, "peerName": peer_name,
            "platform": platform, "person": person,
        }),
        PairingStep::Paired { name } => json!({ "kind": "paired", "name": name }),
        PairingStep::Failed(reason) => {
            json!({ "kind": "failed", "reason": pair_failure(*reason) })
        }
    }
}

fn pair_failure(reason: PairFailure) -> &'static str {
    match reason {
        PairFailure::Used => "used",
        PairFailure::Expired => "expired",
        PairFailure::Refused => "refused",
        PairFailure::Timeout => "timeout",
        PairFailure::NotFromCamera => "notFromCamera",
        PairFailure::Already => "already",
        PairFailure::Other => "other",
    }
}

fn transfer_json(t: &Transfer) -> Value {
    let direction = match t.direction {
        Direction::Sent => "sent",
        Direction::Received => "received",
    };
    let note = t
        .note
        .as_ref()
        .map(|n| json!({ "linkHost": n.link_host, "text": n.text }));
    json!({
        "id": t.id, "direction": direction, "peer": t.peer, "peerName": t.peer_name,
        "names": t.names, "bytes": t.bytes, "state": state_json(&t.state),
        "phrase": { "key": t.phrase.key, "params": t.phrase.params },
        "updated": t.updated, "folder": t.folder, "path": t.path, "note": note,
        "action": t.action.map(action_json), "canRetry": t.can_retry,
        "canCancel": t.can_cancel,
    })
}

fn state_json(state: &SendState) -> Value {
    match state {
        SendState::Preparing => json!({ "kind": "preparing" }),
        SendState::Sending(percent) => json!({ "kind": "sending", "percent": percent }),
        SendState::HeldBy(guardian) => json!({ "kind": "heldBy", "guardian": guardian }),
        SendState::Waiting(reason) => json!({ "kind": "waiting", "reason": wait_json(reason) }),
        SendState::NeedsYou => json!({ "kind": "needsYou" }),
        SendState::Retrying => json!({ "kind": "retrying" }),
        SendState::Delivered(time) => json!({ "kind": "delivered", "time": time }),
        SendState::Declined(time) => json!({ "kind": "declined", "time": time }),
        SendState::Failed(reason, time) => {
            let reason = match reason {
                FailReason::Damaged => "damaged",
                FailReason::NoSpace => "noSpace",
                FailReason::Other => "other",
            };
            json!({ "kind": "failed", "reason": reason, "time": time })
        }
        SendState::Expired(time) => json!({ "kind": "expired", "time": time }),
        SendState::Cancelled(time) => json!({ "kind": "cancelled", "time": time }),
    }
}

fn wait_json(reason: &WaitReason) -> Value {
    match reason {
        WaitReason::Tap => json!({ "kind": "tap" }),
        WaitReason::DeviceOn => json!({ "kind": "deviceOn" }),
        WaitReason::Accept => json!({ "kind": "accept" }),
        WaitReason::OpensApp => json!({ "kind": "opensApp" }),
        WaitReason::QuotaToday(reset) => json!({ "kind": "quotaToday", "reset": reset }),
        WaitReason::Confirmation => json!({ "kind": "confirmation" }),
    }
}

fn action_json(action: Action) -> Value {
    let act = |act| match act {
        Act::OpenLink => "openLink",
        Act::Copy => "copy",
        Act::CopyCode => "copyCode",
        Act::OpenFile => "openFile",
    };
    match action {
        Action::Auto(a) => json!({ "kind": "auto", "act": act(a) }),
        Action::Button(a) => json!({ "kind": "button", "act": act(a) }),
        Action::Show => json!({ "kind": "show" }),
    }
}
