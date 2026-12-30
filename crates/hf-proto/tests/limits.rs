//! `spec/vectors/limits.json`: every limit of wire.md §13 a decoder enforces, at the limit (accepted, round
//! trip byte for byte) and one past it (rejected with the expected error).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod support;

use hf_proto::Error;
use hf_proto::control::{Control, Guardians, PushRegistration, WakeNotice};
use hf_proto::envelope::manifest::Manifest;
use hf_proto::holder::SignedHold;
use hf_proto::identity::card::SignedCard;
use hf_proto::identity::contact_view::RelationSync;
use hf_proto::identity::prekey::SignedPrekey;
use hf_proto::pairing::{Invite, PairFragment, PairRelayFrame};
use hf_proto::push::{PushOutcome, PushRequest, PushResult, SignedPushKeys, WakeBody, WakeToken};
use hf_proto::relay::{
    Capabilities, LiveToClient, MailboxList, PowParams, RelayError, WakeRequest, WatchRequest,
};
use support::{Vector, load};

/// The "now" of every vector (`spec/vectors/README.md`).
const NOW: u64 = 1_797_120_000;

/// Decodes the vector's item with `decode` and checks the outcome.
fn run<T>(v: &Vector, decode: impl Fn(&[u8]) -> Result<T, Error>, encode: impl Fn(&T) -> Vec<u8>) {
    v.check(decode(&v.cbor()), encode);
}

fn identity(v: &Vector) -> bool {
    match v.cddl.as_deref().unwrap() {
        "signed-hold" => run(v, SignedHold::decode, SignedHold::encode),
        "signed-card" => run(v, SignedCard::decode, SignedCard::encode),
        "signed-prekey" => run(v, SignedPrekey::decode, SignedPrekey::encode),
        "manifest" => run(v, Manifest::decode, Manifest::encode),
        "relation-sync" => run(v, RelationSync::decode, RelationSync::encode),
        "guardians" => run(v, Guardians::decode, Guardians::encode),
        "wake-notice" => run(v, WakeNotice::decode, WakeNotice::encode),
        "push-registration" => run(v, PushRegistration::decode, PushRegistration::encode),
        "invite" => run(v, Invite::decode, Invite::encode),
        "pair-relay-frame" => run(v, PairRelayFrame::decode, PairRelayFrame::encode),
        "pair-fragment" => run(v, PairFragment::decode, PairFragment::encode),
        _ => return false,
    }
    true
}

fn relay(v: &Vector) {
    match v.cddl.as_deref().unwrap() {
        "signed-push-keys" => run(v, SignedPushKeys::decode, SignedPushKeys::encode),
        "wake-token" => run(v, WakeToken::decode, WakeToken::encode),
        "push-request" => run(v, PushRequest::decode, PushRequest::encode),
        "push-result" => run(v, PushResult::decode, PushResult::encode),
        "watch-request" => run(v, WatchRequest::decode, WatchRequest::encode),
        "wake-request" => run(v, WakeRequest::decode, WakeRequest::encode),
        "relay-error" => run(v, RelayError::decode, RelayError::encode),
        "capabilities" => run(v, Capabilities::decode, Capabilities::encode),
        "pow-params" => run(v, PowParams::decode, PowParams::encode),
        "live-to-client" => run(v, LiveToClient::decode, LiveToClient::encode),
        "mailbox-list" => run(v, MailboxList::decode, MailboxList::encode),
        "wake-body" => {
            let opened = WakeBody::open(&v.cbor(), None, v.inputs["now"].as_u64().unwrap_or(NOW));
            let want = if v.accept() {
                Ok(())
            } else {
                Err(PushOutcome::WrongUse)
            };
            assert_eq!(opened.map(|_| ()), want, "{}", v.name);
        }
        other => panic!("{}: unhandled rule {other}", v.name),
    }
}

#[test]
fn limit_vectors() {
    let vectors = load("limits");
    for v in &vectors {
        if !identity(v) {
            relay(v);
        }
    }
    // Each limit has its two vectors.
    assert_eq!(vectors.len() % 2, 0);
}

#[test]
fn control_maps_at_their_limits_decode_as_controls() {
    for v in load("limits") {
        let rule = v.cddl.as_deref().unwrap();
        if v.accept() && ["guardians", "wake-notice", "push-registration"].contains(&rule) {
            assert!(!matches!(
                Control::decode(&v.cbor()),
                Err(_) | Ok(Control::Unknown { .. })
            ));
        }
    }
}
