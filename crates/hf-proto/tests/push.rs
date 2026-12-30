//! Push (wire.md §11): the wake-token vectors and the push parts of `relay-api.json` and `signatures.json`
//! round-trip byte for byte, the rejects give their outcome, and the structural rules of the wake body.
//!
//! Opening the age object of a token needs `hf-crypto`: the `push-request` rejects are checked here on the
//! wake body the accept vectors give for the same sealed bytes. The signature of `signed-push-keys` is
//! `hf-crypto`'s too; only its exact signed bytes are checked.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod support;

use hf_proto::Error;
use hf_proto::common::{Ext, Signable};
use hf_proto::push::{
    PushKeys, PushOutcome, PushRequest, PushResult, SignedPushKeys, WakeBody, WakeScope, WakeToken,
};
use support::{Vector, load};

/// The opened wake body of the accept vector whose age object is `sealed`.
fn opened(sealed: &[u8]) -> Vec<u8> {
    load("wake-token")
        .into_iter()
        .find(|v| {
            v.accept()
                && v.cddl.as_deref() == Some("wake-token")
                && v.output_hex("age_object") == sealed
        })
        .unwrap()
        .output_hex("wake_body")
}

fn own_mailbox(body: &[u8]) -> Option<[u8; 16]> {
    match WakeBody::decode(body).ok()?.scope {
        WakeScope::Relation { mailbox, .. } => Some(mailbox),
        WakeScope::SelfToken => None,
    }
}

fn outcome(v: &Vector) -> PushOutcome {
    let code = v.error().strip_prefix("outcome ").unwrap().parse().unwrap();
    PushOutcome::from_code(code).unwrap()
}

fn check_token(v: &Vector) {
    let bytes = v.cbor();
    let token = WakeToken::decode(&bytes).unwrap();
    assert_eq!(token.encode(), bytes, "{}", v.name);
    assert_eq!(token.key_id, v.input_u64("hf_push_key_id"));
    assert_eq!(token.sealed, v.output_hex("age_object"));
    assert_eq!(bytes.len() as u64, v.output_u64("length"));
    let body = v.output_hex("wake_body");
    assert_eq!(hex::decode(&v.parts[0].cbor).unwrap(), body);
    let decoded = WakeBody::decode(&body).unwrap();
    assert_eq!(decoded.encode(), body);
    assert_eq!(decoded.expires, token.expires);
    let opened = WakeBody::open(&body, own_mailbox(&body).as_ref(), decoded.minted);
    assert_eq!(opened, Ok(decoded), "{}", v.name);
}

#[test]
fn wake_token_vectors() {
    let mut checked = 0;
    for v in load("wake-token") {
        let bytes = v.cbor();
        match (v.cddl.as_deref(), v.accept()) {
            (Some("wake-token"), true) => check_token(&v),
            (Some("wake-body"), false) => {
                let now = v.inputs["now"].as_u64().unwrap_or(0);
                let got = WakeBody::open(&bytes, own_mailbox(&bytes).as_ref(), now);
                assert_eq!(got, Err(outcome(&v)), "{}", v.name);
            }
            (Some("push-request"), false) => {
                let request = PushRequest::decode(&bytes).unwrap();
                assert_eq!(request.encode(), bytes);
                let body = opened(&request.token.sealed);
                let got = WakeBody::open(&body, request.mailbox.as_ref(), v.input_u64("now"));
                assert_eq!(got, Err(outcome(&v)), "{}", v.name);
            }
            (Some("signed-push-keys"), accept) => {
                let keys = SignedPushKeys::decode(&bytes).unwrap();
                assert_eq!(keys.encode(), bytes);
                let want = if accept { Ok(()) } else { Err(Error::Rejected) };
                assert_eq!(
                    PushKeys::check(
                        &keys
                            .clone()
                            .verify_with(&hf_proto::common::VerifyCap::for_hf_crypto(), |_| true)
                            .unwrap(),
                        0
                    ),
                    want,
                    "{}",
                    v.name
                );
                if accept {
                    let sig = &v.outputs["signature"];
                    assert_eq!(sig["domain"], PushKeys::DOMAIN);
                    let signed = hex::decode(sig["signed_message"].as_str().unwrap()).unwrap();
                    assert_eq!(keys.signed_bytes(), signed);
                }
            }
            _ => panic!("unhandled vector {}", v.name),
        }
        checked += 1;
    }
    assert_eq!(checked, 9);
}

#[test]
fn push_parts_of_other_files() {
    for v in load("relay-api") {
        match v.cddl.as_deref() {
            Some("push-request") => v.check(PushRequest::decode(&v.cbor()), PushRequest::encode),
            Some("push-result") => v.check(PushResult::decode(&v.cbor()), PushResult::encode),
            _ => {}
        }
    }
    let v = load("signatures")
        .into_iter()
        .find(|v| v.name == "push-keys")
        .unwrap();
    v.check(SignedPushKeys::decode(&v.cbor()), SignedPushKeys::encode);
}

fn relation_body() -> WakeBody {
    WakeBody {
        service: 2,
        push_token: "t".into(),
        topic: "p".into(),
        environment: 1,
        expires: 1000 + 86_400,
        minted: 1000,
        scope: WakeScope::Relation {
            mailbox: [5; 16],
            relation: [7; 16],
        },
        ext: Ext::default(),
    }
}

#[test]
fn wake_body_scope_is_exactly_relation_or_self() {
    let relation = relation_body().encode();
    let self_body = WakeBody {
        scope: WakeScope::SelfToken,
        ..relation_body()
    }
    .encode();
    assert!(WakeBody::decode(&relation).is_ok());
    assert!(WakeBody::decode(&self_body).is_ok());
    // Key 9 `false` instead of `true`.
    let mut false_self = self_body.clone();
    *false_self.last_mut().unwrap() = 0xf4;
    // Relation without key 7: drop `07 50 <16 bytes>`, which sits before the last entry `08 19 03 e8`,
    // and fix the map head.
    let n = relation.len();
    let mut no_relation = [&relation[..n - 22], &relation[n - 4..]].concat();
    no_relation[0] -= 1;
    for bad in [false_self, no_relation] {
        assert_eq!(
            WakeBody::decode(&bad),
            Err(Error::BadRequest),
            "{}",
            hex::encode(&bad)
        );
        assert_eq!(
            WakeBody::open(&bad, None, 0),
            Err(PushOutcome::Undecryptable)
        );
    }
}

#[test]
fn open_checks_in_order() {
    let body = relation_body();
    let bytes = body.encode();
    let mailbox = Some(&[5; 16]);
    assert!(WakeBody::open(&bytes, mailbox, 1000).is_ok());
    assert_eq!(
        WakeBody::open(&bytes, None, 1000),
        Err(PushOutcome::WrongUse)
    );
    assert_eq!(
        WakeBody::open(&bytes, Some(&[6; 16]), 1000),
        Err(PushOutcome::WrongUse)
    );
    // Minted more than 60 s in the future.
    assert_eq!(
        WakeBody::open(&bytes, mailbox, 939),
        Err(PushOutcome::WrongUse)
    );
    assert!(WakeBody::open(&bytes, mailbox, 940).is_ok());
    assert_eq!(
        WakeBody::open(&bytes, mailbox, 1000 + 86_400),
        Err(PushOutcome::Expired)
    );
    let long = WakeBody {
        expires: 1001 + 86_400,
        ..body.clone()
    }
    .encode();
    assert_eq!(
        WakeBody::open(&long, mailbox, 1000),
        Err(PushOutcome::WrongUse)
    );
    let week = WakeBody {
        scope: WakeScope::SelfToken,
        expires: 1000 + 7 * 86_400,
        ..body.clone()
    };
    assert!(WakeBody::open(&week.encode(), None, 1000).is_ok());
    assert_eq!(
        WakeBody::open(&week.encode(), mailbox, 1000),
        Err(PushOutcome::WrongUse)
    );
    let longer = WakeBody {
        expires: week.expires + 1,
        ..week
    };
    assert_eq!(
        WakeBody::open(&longer.encode(), None, 1000),
        Err(PushOutcome::WrongUse)
    );
}

#[test]
fn sizes_and_codes() {
    let token = WakeToken {
        key_id: 1,
        expires: 2,
        sealed: vec![0; 2044],
        ext: Ext::default(),
    };
    assert_eq!(WakeToken::decode(&token.encode()), Err(Error::BadRequest));
    let small = WakeToken {
        sealed: vec![0; 1900],
        ..token
    };
    assert!(WakeToken::decode(&small.encode()).is_ok());
    let request = |n| PushRequest {
        token: small.clone(),
        notice: Some(vec![1; n]),
        mailbox: None,
        ext: Ext::default(),
    };
    assert!(PushRequest::decode(&request(2700).encode()).is_ok());
    assert_eq!(
        PushRequest::decode(&request(2701).encode()),
        Err(Error::BadRequest)
    );
    for code in 1..=6 {
        assert_eq!(
            PushOutcome::from_code(code).map(PushOutcome::code),
            Some(code)
        );
    }
    assert_eq!(
        PushResult::decode(&[0xa1, 0x01, 0x07]),
        Err(Error::BadRequest)
    );
    assert_eq!(PushResult::decode(&[0xa0]), Err(Error::BadRequest));
}

#[test]
fn push_keys_issued_must_not_go_back() {
    let v = load("wake-token")
        .into_iter()
        .find(|v| v.name == "signed-push-keys")
        .unwrap();
    let keys = SignedPushKeys::decode(&v.cbor())
        .unwrap()
        .verify_with(&hf_proto::common::VerifyCap::for_hf_crypto(), |_| true)
        .unwrap();
    assert_eq!(PushKeys::check(&keys, keys.issued), Ok(()));
    assert_eq!(
        PushKeys::check(&keys, keys.issued + 1),
        Err(Error::Rejected)
    );
}
