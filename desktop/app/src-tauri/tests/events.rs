//! Every event of the engine, as the JSON the window reads (`types.ts`).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use hf_core::api::{Direction, Event, NoteView, PairFailure, PairingStep, Phrase, Transfer};
use hf_delivery::{Act, Action, FailReason, SendState, WaitReason};
use homeflight_lib::events::to_json;
use serde_json::{Value, json};

fn pairing(step: PairingStep) -> Value {
    let json = to_json(&Event::Pairing {
        id: "p".into(),
        step,
    });
    assert_eq!(
        (&json["kind"], &json["id"]),
        (&json!("pairing"), &json!("p"))
    );
    json["step"].clone()
}

fn transfer(state: SendState) -> Transfer {
    Transfer {
        id: "01".into(),
        direction: Direction::Received,
        peer: "02".into(),
        peer_name: "Phone".into(),
        names: vec!["a".into()],
        bytes: 3,
        state,
        phrase: Phrase {
            key: "k".into(),
            params: vec![],
        },
        updated: 9,
        folder: Some("Photos".into()),
        path: Some("/in".into()),
        note: Some(NoteView {
            link_host: Some("example.org".into()),
            text: None,
        }),
        action: Some(Action::Button(Act::OpenLink)),
        can_retry: true,
        can_cancel: true,
    }
}

#[test]
fn every_state_of_a_transfer() {
    use SendState as S;
    use WaitReason as W;
    let waiting = |reason: Value| json!({ "kind": "waiting", "reason": reason });
    let ended = |kind: &str| json!({ "kind": kind, "time": 7 });
    let failed = |reason: &str| json!({ "kind": "failed", "reason": reason, "time": 7 });
    let states = [
        (S::Preparing, json!({ "kind": "preparing" })),
        (S::Sending(40), json!({ "kind": "sending", "percent": 40 })),
        (
            S::HeldBy("g".into()),
            json!({ "kind": "heldBy", "guardian": "g" }),
        ),
        (S::Waiting(W::Tap), waiting(json!({ "kind": "tap" }))),
        (
            S::Waiting(W::DeviceOn),
            waiting(json!({ "kind": "deviceOn" })),
        ),
        (S::Waiting(W::Accept), waiting(json!({ "kind": "accept" }))),
        (
            S::Waiting(W::OpensApp),
            waiting(json!({ "kind": "opensApp" })),
        ),
        (
            S::Waiting(W::QuotaToday(7)),
            waiting(json!({ "kind": "quotaToday", "reset": 7 })),
        ),
        (
            S::Waiting(W::Confirmation),
            waiting(json!({ "kind": "confirmation" })),
        ),
        (S::NeedsYou, json!({ "kind": "needsYou" })),
        (S::Retrying, json!({ "kind": "retrying" })),
        (S::Delivered(7), ended("delivered")),
        (S::Declined(7), ended("declined")),
        (S::Failed(FailReason::Damaged, 7), failed("damaged")),
        (S::Failed(FailReason::NoSpace, 7), failed("noSpace")),
        (S::Failed(FailReason::Other, 7), failed("other")),
        (S::Expired(7), ended("expired")),
        (S::Cancelled(7), ended("cancelled")),
    ];
    for (state, expected) in states {
        let json = to_json(&Event::Transfer(transfer(state)));
        assert_eq!(json["transfer"]["state"], expected);
    }
}

#[test]
fn a_whole_transfer() {
    let json = to_json(&Event::Transfer(transfer(SendState::Preparing)));
    assert_eq!(
        json,
        json!({ "kind": "transfer", "transfer": {
            "id": "01", "direction": "received", "peer": "02", "peerName": "Phone",
            "names": ["a"], "bytes": 3, "state": { "kind": "preparing" },
            "phrase": { "key": "k", "params": [] }, "updated": 9, "folder": "Photos",
            "path": "/in", "note": { "linkHost": "example.org", "text": null },
            "action": { "kind": "button", "act": "openLink" }, "canRetry": true,
            "canCancel": true,
        }})
    );
}

#[test]
fn every_step_of_a_pairing() {
    assert_eq!(
        pairing(PairingStep::ShowLink("l".into())),
        json!({ "kind": "showLink", "link": "l" })
    );
    assert_eq!(
        pairing(PairingStep::ShowCode("c".into())),
        json!({ "kind": "showCode", "code": "c" })
    );
    let emojis = ["a", "b", "c", "d"].map(str::to_owned);
    assert_eq!(
        pairing(PairingStep::Emojis {
            emojis,
            peer_name: "Ana".into(),
            platform: 6,
            person: true,
        }),
        json!({
            "kind": "emojis", "emojis": ["a", "b", "c", "d"], "peerName": "Ana",
            "platform": 6, "person": true,
        })
    );
    assert_eq!(
        pairing(PairingStep::Paired { name: "Ana".into() }),
        json!({ "kind": "paired", "name": "Ana" })
    );
    for (failure, reason) in [
        (PairFailure::Used, "used"),
        (PairFailure::Expired, "expired"),
        (PairFailure::Refused, "refused"),
        (PairFailure::Timeout, "timeout"),
        (PairFailure::NotFromCamera, "notFromCamera"),
        (PairFailure::Other, "other"),
    ] {
        assert_eq!(
            pairing(PairingStep::Failed(failure)),
            json!({ "kind": "failed", "reason": reason })
        );
    }
}

#[test]
fn the_other_events_and_every_action() {
    assert_eq!(to_json(&Event::Device), json!({ "kind": "device" }));
    assert_eq!(
        to_json(&Event::Destinations),
        json!({ "kind": "destinations" })
    );
    assert_eq!(
        to_json(&Event::FirstSend {
            id: "i".into(),
            from: "Ana".into(),
            count: 2,
            bytes: 3,
        }),
        json!({ "kind": "firstSend", "id": "i", "from": "Ana", "count": 2, "bytes": 3 })
    );
    let act = |action| {
        to_json(&Event::Act {
            id: "i".into(),
            action,
        })["action"]
            .clone()
    };
    for (value, name) in [
        (Act::OpenLink, "openLink"),
        (Act::Copy, "copy"),
        (Act::CopyCode, "copyCode"),
        (Act::OpenFile, "openFile"),
    ] {
        assert_eq!(
            act(Action::Auto(value)),
            json!({ "kind": "auto", "act": name })
        );
        assert_eq!(
            act(Action::Button(value)),
            json!({ "kind": "button", "act": name })
        );
    }
    assert_eq!(act(Action::Show), json!({ "kind": "show" }));
}

#[test]
fn a_cleared_list_says_only_so() {
    assert_eq!(to_json(&Event::History), json!({ "kind": "history" }));
}
