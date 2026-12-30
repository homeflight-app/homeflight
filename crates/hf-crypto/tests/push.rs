//! Wake tokens (wire.md §11): the vectors opened as `hf-push` opens them, sealing to the current key of a
//! verified key list, and the outcomes of §11.3 rule 1.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod support;

use hf_crypto::keys::Signer;
use hf_crypto::push::{PushSecret, current_key, open_wake_token, seal_wake_token};
use hf_crypto::{Error, verify};
use hf_proto::common::{Ext, Verified};
use hf_proto::push::{
    PushKey, PushKeys, PushOutcome, PushRequest, SignedPushKeys, WakeBody, WakeToken,
};
use support::items::NOW;
use support::{arr, cbor, find, unhex};

fn vector_secret() -> PushSecret {
    let v = find("wake-token", "wake-token-relation");
    PushSecret::from_secret(1, v["outputs"]["age_identity"].as_str().unwrap()).unwrap()
}

fn vector_keys() -> Verified<PushKeys> {
    let v = find("wake-token", "signed-push-keys");
    let signed = SignedPushKeys::decode(&cbor(&v)).unwrap();
    verify::push_keys(signed, &arr(&v["inputs"]["push_signing_pk"]), 0).unwrap()
}

fn request(token: WakeToken, mailbox: Option<[u8; 16]>) -> PushRequest {
    PushRequest {
        token,
        notice: None,
        mailbox,
        ext: Ext::default(),
    }
}

fn relation_mailbox(body: &WakeBody) -> Option<[u8; 16]> {
    match body.scope {
        hf_proto::push::WakeScope::Relation { mailbox, .. } => Some(mailbox),
        hf_proto::push::WakeScope::SelfToken => None,
    }
}

#[test]
fn opens_the_vector_tokens() {
    let secrets = [vector_secret()];
    for name in ["wake-token-relation", "wake-token-self"] {
        let v = find("wake-token", name);
        let o = &v["outputs"];
        assert_eq!(secrets[0].recipient(), v["inputs"]["hf_push_recipient"]);
        let token = WakeToken::decode(&cbor(&v)).unwrap();
        assert_eq!(token.sealed, unhex(&o["age_object"]));
        let expected = WakeBody::decode(&unhex(&o["wake_body"])).unwrap();
        let body = open_wake_token(&request(token, relation_mailbox(&expected)), &secrets, NOW);
        assert_eq!(body, Ok(expected), "{name}");
    }
}

#[test]
fn push_requests_of_the_vectors() {
    let secrets = [vector_secret()];
    for name in ["self-token-with-mailbox", "relation-token-other-mailbox"] {
        let v = find("wake-token", name);
        let req = PushRequest::decode(&cbor(&v)).unwrap();
        let now = v["inputs"]["now"].as_u64().unwrap();
        assert_eq!(
            open_wake_token(&req, &secrets, now),
            Err(PushOutcome::WrongUse),
            "{name}"
        );
    }
}

/// The vector's wake body, as its exact bytes, sealed to key 1 of the vector's key list and opened with
/// the vector's identity for a request on the relation's mailbox.
fn reseal(name: &str) -> Result<WakeBody, PushOutcome> {
    let v = find("wake-token", name);
    let now = v["inputs"]["now"].as_u64().unwrap_or(NOW);
    let token = WakeToken {
        key_id: 1,
        expires: now,
        sealed: age_seal(&vector_keys().keys[0].recipient, &cbor(&v)),
        ext: Ext::default(),
    };
    let mailbox = Some(arr(&serde_json::json!("e0ad68ba088bcce107f8f8ed4f221636")));
    open_wake_token(&request(token, mailbox), &[vector_secret()], now)
}

#[allow(deprecated)]
fn age_seal(recipient: &str, plaintext: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let to: age::x25519::Recipient = recipient.parse().unwrap();
    let enc = age::Encryptor::with_recipients(std::iter::once(&to as &dyn age::Recipient)).unwrap();
    let mut out = Vec::new();
    let mut w = enc.wrap_output(&mut out).unwrap();
    w.write_all(plaintext).unwrap();
    w.finish().unwrap();
    out
}

#[test]
fn outcomes_of_the_vectors() {
    assert_eq!(
        reseal("wake-body-both-scopes"),
        Err(PushOutcome::Undecryptable)
    );
    assert_eq!(
        reseal("relation-token-over-24h"),
        Err(PushOutcome::WrongUse)
    );
    assert_eq!(
        reseal("relation-token-minted-over-24h-ago"),
        Err(PushOutcome::Expired)
    );
}

#[test]
fn seals_to_the_current_key_and_round_trips() {
    let keys = vector_keys();
    let v = find("wake-token", "wake-token-self");
    let body = WakeBody::decode(&unhex(&v["outputs"]["wake_body"])).unwrap();
    let token = seal_wake_token(&keys, &body, NOW).unwrap();
    assert_eq!((token.key_id, token.expires), (1, body.expires));
    let req = request(token, None);
    assert_eq!(open_wake_token(&req, &[vector_secret()], NOW), Ok(body));
    // Another key id, or the right id with another secret, does not open.
    let other = [
        PushSecret::generate(1),
        PushSecret::from_secret(2, &vector_secret().to_secret()).unwrap(),
    ];
    assert_eq!(
        open_wake_token(&req, &other, NOW),
        Err(PushOutcome::Undecryptable)
    );
}

#[test]
fn key_choice() {
    let (a, b) = (PushSecret::generate(1), PushSecret::generate(2));
    let key = |s: &PushSecret, not_after| PushKey {
        key_id: s.key_id(),
        recipient: s.recipient(),
        not_after,
        ext: Ext::default(),
    };
    let list = PushKeys {
        keys: vec![key(&b, NOW + 10), key(&a, NOW + 100)],
        issued: NOW,
        ext: Ext::default(),
    };
    let signer = hf_crypto::keys::PushSigningKey::generate().unwrap();
    let pinned = signer.public();
    let keys = verify::push_keys(signer.sign(list), &pinned, 0).unwrap();
    // The highest id while it lasts, then the other one, then none.
    assert_eq!(current_key(&keys, NOW + 10).unwrap().key_id, 2);
    assert_eq!(current_key(&keys, NOW + 11).unwrap().key_id, 1);
    assert!(current_key(&keys, NOW + 101).is_none());
    let v = find("wake-token", "wake-token-self");
    let body = WakeBody::decode(&unhex(&v["outputs"]["wake_body"])).unwrap();
    assert_eq!(
        seal_wake_token(&keys, &body, NOW + 101),
        Err(Error::Expired)
    );
    let token = seal_wake_token(&keys, &body, NOW + 11).unwrap();
    assert_eq!(
        open_wake_token(&request(token, None), &[a, b], NOW).map(|b| b.minted),
        Ok(body.minted)
    );
}

#[test]
fn push_key_list_over_400_days_is_rejected() {
    let v = find("wake-token", "push-keys-not-after-401-days");
    let signed = SignedPushKeys::decode(&cbor(&v)).unwrap();
    let pinned = arr(&v["inputs"]["push_signing_pk"]);
    assert_eq!(
        verify::push_keys(signed, &pinned, 0).map(|_| ()),
        Err(Error::Rejected)
    );
}

#[test]
fn token_sealed_to_another_key_of_a_held_id_is_undecryptable() {
    // Key id 1 is held, but the token was sealed to another key under that id (outcome 4).
    let v = find("wake-token", "wake-token-self");
    let body = unhex(&v["outputs"]["wake_body"]);
    let token = WakeToken {
        key_id: 1,
        expires: NOW + 60,
        sealed: age_seal(&PushSecret::generate(1).recipient(), &body),
        ext: Ext::default(),
    };
    assert_eq!(
        open_wake_token(&request(token, None), &[vector_secret()], NOW),
        Err(PushOutcome::Undecryptable)
    );
}

#[test]
fn plaintext_over_the_limit_is_undecryptable() {
    let limit = usize::try_from(hf_proto::limits::WAKE_TOKEN_MAX).unwrap();
    let token = WakeToken {
        key_id: 1,
        expires: NOW + 60,
        sealed: age_seal(&vector_secret().recipient(), &vec![0; limit + 1]),
        ext: Ext::default(),
    };
    assert_eq!(
        open_wake_token(&request(token, None), &[vector_secret()], NOW),
        Err(PushOutcome::Undecryptable)
    );
}

#[test]
fn seal_refuses_a_body_hf_push_would_refuse() {
    // A self token may live 7 days after `minted`; one second more is outcome 6 at `hf-push`, so it is
    // not sealed.
    let keys = vector_keys();
    let v = find("wake-token", "wake-token-self");
    let mut body = WakeBody::decode(&unhex(&v["outputs"]["wake_body"])).unwrap();
    body.expires = body.minted + 7 * 24 * 3600;
    assert!(seal_wake_token(&keys, &body, NOW).is_ok());
    body.expires += 1;
    assert_eq!(seal_wake_token(&keys, &body, NOW), Err(Error::BadRequest));
}
